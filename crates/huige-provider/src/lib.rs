//! Transport for a user-configured OpenAI-compatible HTTPS text provider.
mod settings;
use serde_json::{Value, json};
pub use settings::ChatRoute;
use settings::SessionKey;
use std::{io, time::Duration};
use zed_reqwest::Url;

pub mod comfy_workflow;

const MAX_RESPONSE: usize = 160_000;

pub trait TextProvider {
    fn complete(&self, model: &str, system: &str, input: &str) -> io::Result<String>;
}

/// Single request in a bounded tool-calling task. The host owns tool execution.
pub trait ToolProvider {
    fn turn(&self, model: &str, messages: &[Value], tools: &[Value]) -> io::Result<Value>;
}

/// Ephemeral chat transport. Do not persist the connection or its credential.
///
/// ```compile_fail
/// fn persist(chat: &huige_provider::ChatCompletions<'_>) {
///     let _ = serde_json::to_string(chat);
/// }
/// ```
#[derive(Debug)]
pub struct ChatCompletions<'a> {
    route: ChatRoute,
    key: SessionKey<'a>,
}
impl<'a> ChatCompletions<'a> {
    /// Compatibility API for callers that select a model per request.
    /// For fixed settings use `ChatRoute::new(base, model)?.bind(key)?`.
    pub fn new(base: &str, key: &'a str) -> io::Result<Self> {
        ChatRoute::per_request(base)?.bind(key)
    }

    /// Only an explicitly pinned transport can match a new settings snapshot.
    /// A change of path, host, port or model must prompt a fresh binding.
    pub fn bound_to(&self, route: &ChatRoute) -> bool {
        &self.route == route
    }

    pub fn diagnostics(&self) -> Value {
        self.route.diagnostics()
    }
}
impl TextProvider for ChatCompletions<'_> {
    fn complete(&self, model: &str, system: &str, input: &str) -> io::Result<String> {
        let model = self.route.checked_model(model)?;
        request_at(self.route.url.clone(), &self.key, model, system, input)
    }
}

impl ToolProvider for ChatCompletions<'_> {
    fn turn(&self, model: &str, messages: &[Value], tools: &[Value]) -> io::Result<Value> {
        let model = self.route.checked_model(model)?;
        let mut body = json!({"model":model,"stream":false,"messages":messages});
        if !tools.is_empty() {
            body["tools"] = json!(tools);
        }
        request_message(self.route.url.clone(), &self.key, body)
    }
}

fn request_at(
    url: Url,
    key: &SessionKey<'_>,
    model: &str,
    system: &str,
    input: &str,
) -> io::Result<String> {
    let message = request_message(
        url,
        key,
        json!({
            "model":model,
            "stream":false,
            "messages":[{"role":"system","content":system},{"role":"user","content":input}]
        }),
    )?;
    message
        .get("content")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| invalid("模型 API 没有返回文字提案"))
}

fn request_message(url: Url, key: &SessionKey<'_>, body: Value) -> io::Result<Value> {
    key.check_json(&body)?;
    let body = body.to_string();
    // No redirects: never forward the configured key or project data to a different host.
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|_| invalid("无法启动模型 API 连接"))?;
    runtime.block_on(async move {
        let client = zed_reqwest::Client::builder()
            .no_proxy()
            .redirect_policy(zed_reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(90))
            .build()
            .map_err(|_| invalid("无法初始化模型 API 连接"))?;
        let request = key
            .authorize(client.post(url).header("content-type", "application/json"))
            .body(body);
        let mut response = request.send().await.map_err(|error| {
            invalid(if error.is_timeout() {
                "模型 API 响应超时"
            } else {
                "连不上模型 API，请检查 HTTPS 地址和网络"
            })
        })?;
        if !response.status().is_success() {
            return Err(io::Error::other(format!(
                "模型 API 返回 HTTP {}，请检查 Key、模型 ID、额度或服务状态",
                response.status().as_u16()
            )));
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| invalid("模型 API 回复中断"))?
        {
            if bytes.len().saturating_add(chunk.len()) > MAX_RESPONSE {
                return Err(invalid("模型 API 回复过大"));
            }
            bytes.extend_from_slice(&chunk);
        }
        let result: Value =
            serde_json::from_slice(&bytes).map_err(|_| invalid("模型 API 回复不是 JSON"))?;
        checked_message(result, key)
    })
}

fn checked_message(result: Value, key: &SessionKey<'_>) -> io::Result<Value> {
    let message = result
        .pointer("/choices/0/message")
        .filter(|m| m.is_object())
        .ok_or_else(|| invalid("模型 API 没有返回消息"))?;
    key.check_json(message)?;
    Ok(message.clone())
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use settings::api_endpoint;
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::TcpListener,
        thread,
    };

    #[test]
    fn endpoint_requires_https_and_normalizes_base_or_full_chat_route() {
        for bad in [
            "http://example.test/v1",
            "https://user:pass@example.test/v1",
            "https://example.test/v1?token=x",
            "https://example.test/v1#fragment",
            "file:///secret",
        ] {
            assert!(api_endpoint(bad).is_err());
        }
        for base in [
            "https://example.test/custom/v1/",
            "https://example.test/custom/v1/chat/completions",
        ] {
            assert_eq!(
                api_endpoint(base).unwrap().as_str(),
                "https://example.test/custom/v1/chat/completions"
            );
        }
    }

    #[test]
    fn transport_uses_bearer_auth_and_parses_the_response() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let mock = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(4)))
                .unwrap();
            let mut reader = BufReader::new(&mut socket);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            assert!(line.starts_with("POST /v1/chat/completions "));
            let mut length = 0;
            let mut authenticated = false;
            loop {
                line.clear();
                assert_ne!(reader.read_line(&mut line).unwrap(), 0);
                if line == "\r\n" {
                    break;
                }
                authenticated |= line
                    .trim_end()
                    .eq_ignore_ascii_case("authorization: Bearer mock-test-key");
                if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap();
                }
            }
            assert!(authenticated);
            let mut request = vec![0; length];
            reader.read_exact(&mut request).unwrap();
            let payload: Value = serde_json::from_slice(&request).unwrap();
            let input = payload
                .pointer("/messages/1/content")
                .unwrap()
                .as_str()
                .unwrap();
            assert_eq!(input, "test input");
            let response = json!({"choices":[{"message":{"content":"{\"panels\":[{\"note\":\"镜头拉近\"}]}"}}]}).to_string();
            write!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",response.len(),response).unwrap();
        });
        let url = Url::parse(&format!("http://127.0.0.1:{port}/v1/chat/completions")).unwrap();
        let result = request_at(
            url,
            &SessionKey::new("mock-test-key").unwrap(),
            "mock-model",
            "system",
            "test input",
        )
        .unwrap();
        mock.join().unwrap();
        assert!(result.contains("镜头拉近"));
    }
}
