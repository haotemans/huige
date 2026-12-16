//! In-process configuration only. No OS keychain, I/O, or authority to generate images.
use super::{ChatCompletions, invalid};
use serde_json::{Value, json};
use std::{fmt, io};
use zed_reqwest::{RequestBuilder, Url};

/// Immutable, comparable destination for an explicitly chosen chat model.
/// Compare this object, not its redacted diagnostic projection. A new route
/// needs a new binding; nothing here retrieves or forwards a prior credential.
///
/// ```
/// # fn main() -> std::io::Result<()> {
/// use huige_provider::{ChatRoute, TextProvider, ToolProvider};
/// let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
/// listener.set_nonblocking(true)?;
/// let base = format!("https://{}/v1", listener.local_addr()?);
/// let chat = ChatRoute::new(&base, "selected")?.bind("synthetic-session-key")?;
/// assert!(chat.bound_to(&ChatRoute::new(&base, "selected")?));
/// assert!(chat.complete("different", "system", "draft").is_err());
/// assert!(chat.turn("different", &[], &[]).is_err());
/// assert!(chat.complete("selected", "system", "oops synthetic-session-key").is_err());
/// assert_eq!(listener.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
/// # Ok(())
/// # }
/// ```
///
/// ```compile_fail
/// fn persist(route: &huige_provider::ChatRoute) {
///     let _ = serde_json::to_string(route);
/// }
/// ```
#[derive(Eq, PartialEq)]
pub struct ChatRoute {
    pub(super) url: Url,
    // None only for the backwards-compatible per-request model API.
    model: Option<String>,
}

impl ChatRoute {
    pub fn new(base: &str, model: &str) -> io::Result<Self> {
        Ok(Self {
            url: api_endpoint(base)?,
            model: Some(model_id(model)?.to_owned()),
        })
    }

    pub(super) fn per_request(base: &str) -> io::Result<Self> {
        Ok(Self {
            url: api_endpoint(base)?,
            model: None,
        })
    }

    /// Bind a session-only secret after the host accepts this route.
    pub fn bind(self, key: &str) -> io::Result<ChatCompletions<'_>> {
        let key = SessionKey::new(key)?;
        key.check(self.url.as_str())?;
        if let Some(model) = &self.model {
            key.check(model)?;
        }
        Ok(ChatCompletions { route: self, key })
    }

    pub(super) fn checked_model<'m>(&self, model: &'m str) -> io::Result<&'m str> {
        let model = model_id(model)?;
        if self.model.as_ref().is_some_and(|pinned| pinned != model) {
            return Err(invalid("对话模型已变更，请重新绑定连接设置"));
        }
        Ok(model)
    }

    /// Explicit allowlist: even custom hosts, path segments and model IDs can
    /// contain private tenant data. Never export key material or a fingerprint.
    pub fn diagnostics(&self) -> Value {
        json!({
            "transport": "https",
            "protocol": "chat_completions",
            "model_pinned": self.model.is_some()
        })
    }
}

impl fmt::Debug for ChatRoute {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChatRoute")
            .field("model_pinned", &self.model.is_some())
            .finish_non_exhaustive()
    }
}

pub(super) struct SessionKey<'a>(&'a str);

impl fmt::Debug for SessionKey<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

impl<'a> SessionKey<'a> {
    pub(super) fn new(raw: &'a str) -> io::Result<Self> {
        let key = raw.trim_matches(' ');
        if key.is_empty() || key.len() > 2_048 || !key.bytes().all(|b| (33..=126).contains(&b)) {
            return Err(invalid("请填写有效的 API Key"));
        }
        Ok(Self(key))
    }

    pub(super) fn authorize(&self, request: RequestBuilder) -> RequestBuilder {
        // zed-reqwest marks the Authorization header sensitive.
        request.bearer_auth(self.0)
    }

    // Prevent accidental literal copies or provider echoes reaching settings,
    // tool arguments or journals. Short development keys are only matched as
    // whole values to avoid e.g. a single letter rejecting most messages.
    pub(super) fn check(&self, value: &str) -> io::Result<()> {
        if value == self.0 || (self.0.len() >= 8 && value.contains(self.0)) {
            return Err(invalid("请勿在配置或消息内容中包含 API Key"));
        }
        Ok(())
    }

    pub(super) fn check_json(&self, value: &Value) -> io::Result<()> {
        match value {
            Value::Object(fields) => fields.iter().try_for_each(|(name, value)| {
                self.check(name)?;
                self.check_json(value)
            }),
            Value::Array(items) => items.iter().try_for_each(|item| self.check_json(item)),
            Value::String(text) => self.check(text),
            _ => Ok(()),
        }
    }
}

fn model_id(model: &str) -> io::Result<&str> {
    let model = model.trim_matches(' ');
    if model.is_empty() || model.len() > 160 || model.chars().any(char::is_control) {
        return Err(invalid("请填写有效的对话模型 ID"));
    }
    Ok(model)
}

pub(super) fn api_endpoint(base: &str) -> io::Result<Url> {
    // Reject ambiguous authority syntax before URL normalization can silently
    // discard controls, interpret backslashes or drop empty userinfo.
    let base = base.trim_matches(' ');
    let Some((_, remainder)) = base.split_once("://") else {
        return Err(invalid("请输入有效的 HTTPS API 地址"));
    };
    let authority = remainder.split(['/', '?', '#']).next().unwrap_or_default();
    if base.len() > 8192
        || authority.is_empty()
        || authority.contains('@')
        || base.contains('\\')
        || base.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(invalid("请输入有效的 HTTPS API 地址"));
    }
    let mut url = Url::parse(base).map_err(|_| invalid("请输入有效的 HTTPS API 地址"))?;
    if url.scheme() != "https"
        || url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(invalid("API 地址必须用 HTTPS，不能内嵌凭证、查询或片段"));
    }
    let path = url.path().trim_end_matches('/');
    let path = if path.ends_with("/chat/completions") {
        path.to_owned()
    } else {
        format!("{path}/chat/completions")
    };
    url.set_path(&path);
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{TextProvider, ToolProvider, checked_message};

    const BASE: &str = "https://private-tenant.invalid:8443/secret-project/v1";
    const MODEL: &str = "private-model";
    const KEY: &str = "synthetic-test-secret";
    const TASK: &str = "private-prompt";

    fn assert_redacted(text: &str) {
        for marker in [KEY, MODEL, "private-tenant", "secret-project", TASK] {
            assert!(!text.contains(marker), "sensitive diagnostic output");
        }
    }

    fn assert_denied<T>(result: io::Result<T>) {
        let error = result.err().expect("must fail locally before network I/O");
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert_redacted(&format!("{error} {error:?}"));
    }

    #[test]
    fn pinned_credential_cannot_follow_changed_endpoint_or_model() {
        let chat = ChatRoute::new(BASE, MODEL).unwrap().bind(KEY).unwrap();
        let canonical = ChatRoute::new(
            "HTTPS://PRIVATE-tenant.invalid:8443/secret-project/v1/chat/completions/",
            " private-model ",
        )
        .unwrap();
        assert!(chat.bound_to(&canonical));
        for changed in [
            ChatRoute::new("https://other.invalid:8443/secret-project/v1", MODEL),
            ChatRoute::new("https://private-tenant.invalid/secret-project/v1", MODEL),
            ChatRoute::new("https://private-tenant.invalid:8443/other/v1", MODEL),
            ChatRoute::new(BASE, "another-model"),
        ] {
            assert!(!chat.bound_to(&changed.unwrap()));
        }
        assert_denied(chat.complete("another-model", "system", TASK));
        assert_denied(chat.turn("another-model", &[json!({"content":TASK})], &[]));
        let legacy = ChatCompletions::new(BASE, KEY).unwrap();
        assert!(!legacy.bound_to(&canonical));
        assert_denied(legacy.complete("", "system", TASK));
        assert_denied(legacy.turn("invalid\nmodel", &[], &[]));
    }

    #[test]
    fn diagnostics_and_auth_header_debug_do_not_expose_config_or_key() {
        let route = ChatRoute::new(BASE, MODEL).unwrap();
        let expected = json!({
            "transport":"https",
            "protocol":"chat_completions",
            "model_pinned":true
        });
        assert_eq!(route.diagnostics(), expected);
        assert_redacted(&format!("{route:?}"));
        let chat = route.bind(KEY).unwrap();
        assert_eq!(chat.diagnostics(), expected);
        assert_redacted(&format!("{chat:#?} {}", chat.diagnostics()));
        let client = zed_reqwest::Client::builder().no_proxy().build().unwrap();
        let request = chat.key.authorize(client.post(BASE)).build().unwrap();
        let auth = &request.headers()["authorization"];
        assert!(auth.is_sensitive());
        assert_redacted(&format!("{auth:?}"));
    }

    #[test]
    fn invalid_or_ambiguous_settings_return_only_static_errors() {
        for bad in [
            "https://@private-tenant.invalid",
            "https:///private-tenant.invalid",
            "https:private-tenant.invalid",
            "https://private-tenant.invalid\n.extra",
            "https://private-tenant.invalid\\path",
            "https://private-tenant.invalid/path with space",
            &format!("https://name:{KEY}@private-tenant.invalid"),
            &format!("{BASE}?token={KEY}"),
            &format!("{BASE}#{KEY}"),
            &format!("{BASE}/{}", "x".repeat(8192)),
        ] {
            assert_denied(ChatRoute::new(bad, MODEL));
        }
        for bad in [" ", "private-model\r", &"a".repeat(161)] {
            assert_denied(ChatRoute::new(BASE, bad));
        }
        for bad in [
            "",
            " ",
            "\nsynthetic-test-secret",
            "test key",
            &"a".repeat(2049),
        ] {
            assert_denied(ChatCompletions::new(BASE, bad));
        }
        assert_denied(ChatCompletions::new(&format!("{BASE}/{KEY}"), KEY));
        assert_denied(ChatRoute::new(BASE, KEY).unwrap().bind(KEY));
    }

    #[test]
    fn credential_copies_rejected_before_transport_or_return_to_agent() {
        let chat = ChatRoute::new(BASE, MODEL).unwrap().bind(KEY).unwrap();
        assert_denied(chat.complete(MODEL, "system", &format!("{TASK}: {KEY}")));
        assert_denied(chat.turn(MODEL, &[], &[json!({"function":{"description":KEY}})]));
        for message in [
            json!({"content": format!("{TASK} {KEY}")}),
            json!({"tool_calls":[{"function":{"arguments":format!("{{\"note\":\"{KEY}\"}}")}}]}),
        ] {
            let response = json!({"choices":[{"message": message}]});
            assert_denied(checked_message(response, &chat.key));
        }
        let valid = json!({"content":"镜头拉近"});
        let response = json!({"choices":[{"message":valid}]});
        assert_eq!(checked_message(response, &chat.key).unwrap(), valid);
    }
}
