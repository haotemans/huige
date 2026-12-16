//! Narrow opt-in read/preview profile. No Store, paths, tools from other workspaces,
//! provider, queue or write authority are passed to dispatch.
use super::{PromptDraft, PromptModel, ToolCall, ToolContext, ToolResult};
use crate::sync::PromptSnapshot;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Value, json};

pub fn registry() -> Value {
    let mut schema = super::prompt_draft_parameters();
    schema["properties"]["expectedVersion"] = json!({
        "type": "string", "pattern": "^(0|[1-9][0-9]{0,18})$",
        "description": "原样传入 read_current_prompt 的 version。不得用数字替代。"
    });
    schema["properties"]["negative"]["description"] =
        json!("省略保留原负面词，空字符串表示建议清空。每个提示词限 16 KiB UTF-8。");
    schema["required"] = json!(["expectedVersion", "model", "positive"]);
    json!([
        {
            "name": "read_current_prompt",
            "description": "仅获取当前工作室已保存的正负提示词及版本号。",
            "parameters": {"type":"object", "properties":{}, "additionalProperties":false}
        },
        {
            "name": "preview_prompt_draft",
            "description": "校验与指定版本对应的正负词草稿，仅返回预览，不保存、不出图。",
            "parameters": schema
        }
    ])
}

// Omitted fields mean preserve; explicit null is not a string.
fn negative<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    String::deserialize(d).map(Some)
}

#[derive(Deserialize)]
#[serde(
    tag = "name",
    content = "arguments",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum Call {
    ReadCurrentPrompt {},
    PreviewPromptDraft {
        #[serde(rename = "expectedVersion")]
        expected_version: String,
        model: PromptModel,
        positive: String,
        #[serde(default, deserialize_with = "negative")]
        negative: Option<String>,
    },
}

/// JSON profiles require *objects*. Serde can also read positional arrays into
/// structs; reject those, then decode the original bytes to reject duplicate keys.
/// Fixed diagnostics avoid echoing arbitrary field names or model content.
pub fn decode(bytes: &[u8]) -> Result<Call, &'static str> {
    const INVALID: &str = "无效的提示词工具请求";
    let shape: Value = serde_json::from_slice(bytes).map_err(|_| INVALID)?;
    if !shape["arguments"].is_object() {
        return Err(INVALID);
    }
    serde_json::from_slice(bytes).map_err(|_| INVALID)
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Reply<'a> {
    CurrentPrompt {
        version: String,
        positive: &'a str,
        negative: &'a str,
    },
    Preview {
        version: String,
        model: PromptModel,
        positive: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        negative: Option<String>,
    },
}

pub fn dispatch(call: Call, snapshot: &PromptSnapshot) -> Result<Reply<'_>, String> {
    let version = snapshot.version.to_string();
    match call {
        Call::ReadCurrentPrompt {} => Ok(Reply::CurrentPrompt {
            version,
            positive: &snapshot.positive,
            negative: &snapshot.negative,
        }),
        Call::PreviewPromptDraft {
            expected_version,
            model,
            positive,
            negative,
        } => {
            if expected_version != version {
                return Err("工作室版本已变化或格式不正确，请重新读取并检查修改。".into());
            }
            let draft = PromptDraft {
                model,
                positive,
                negative,
            };
            let result = super::dispatch(
                ToolCall::SubmitPromptDraft(draft),
                ToolContext {
                    catalog: None,
                    selected: None,
                },
            )?;
            let ToolResult::NeedsUserApproval { draft } = result else {
                return Err("无法校验提示词草稿。".into());
            };
            Ok(Reply::Preview {
                version,
                model: draft.model,
                positive: draft.positive,
                negative: draft.negative,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_projection_keeps_large_versions_exact_and_preserves_omitted_fields() {
        let snapshot = PromptSnapshot {
            version: 9_007_199_254_740_993,
            positive: "原文".into(),
            negative: "保留".into(),
            undo_version: Some(3),
        };
        let version = "9007199254740993";
        let read = dispatch(Call::ReadCurrentPrompt {}, &snapshot).unwrap();
        assert_eq!(
            serde_json::to_value(read).unwrap(),
            json!({
                "status":"current_prompt","version":version,"positive":"原文","negative":"保留"
            })
        );
        let mut call = json!({"name":"preview_prompt_draft","arguments":{
            "expectedVersion":version,"model":"novelai","positive":"  夜景  "
        }});
        let preview = |v: &Value| {
            dispatch(decode(&serde_json::to_vec(v).unwrap()).unwrap(), &snapshot)
                .map(|r| serde_json::to_value(r).unwrap())
        };
        assert_eq!(
            preview(&call).unwrap(),
            json!({
                "status":"preview","version":version,"model":"novelai","positive":"夜景"
            })
        );
        call["arguments"]["negative"] = json!("");
        assert_eq!(preview(&call).unwrap()["negative"], "");
        for invalid in ["9007199254740992", "09007199254740993", "-1", ""] {
            call["arguments"]["expectedVersion"] = json!(invalid);
            assert!(preview(&call).is_err());
        }
        call["arguments"]["expectedVersion"] = json!(version);
        call["arguments"]["positive"] = json!("绘".repeat(6000));
        assert!(preview(&call).is_err());
    }

    #[test]
    fn restricted_profile_rejects_extra_authority_and_bad_field_types() {
        assert!(
            decode(
                br#"{"name":"read_current_prompt","name":"read_current_prompt","arguments":{}}"#
            )
            .is_err()
        );
        assert!(decode(br#"{"name":"read_current_prompt","arguments":[]}"#).is_err());
        for payload in [
            json!({"name":"read_current_prompt","arguments":{"path":"other"}}),
            json!({"name":"read_current_prompt","arguments":{},"approve":true}),
            json!({"name":"read_current_prompt","arguments":[]}),
            json!({"name":"read_selected_panel","arguments":{}}),
            json!({"name":"generate_image","arguments":{}}),
            json!({"name":"preview_prompt_draft","arguments":{
                "expectedVersion": 1, "model":"anima","positive":"ok"
            }}),
            json!({"name":"preview_prompt_draft","arguments":{
                "expectedVersion":"1","model":"anima","positive":"ok","negative":null
            }}),
            json!({"name":"preview_prompt_draft","arguments":{
                "expectedVersion":"1","model":"anima","positive":"ok","approve":true
            }}),
        ] {
            assert!(
                decode(&serde_json::to_vec(&payload).unwrap()).is_err(),
                "{payload}"
            );
        }
    }
}
