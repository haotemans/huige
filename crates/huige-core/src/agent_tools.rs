//! Provider-neutral tool boundary. Tool calls return data or a proposal, never a canvas write.
pub mod prompt;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    prompt_writer::PromptModel,
    skills::Dialogue,
    tags::{TagCatalog, TagCategory, TagOperation, TagQuery, TagResponse},
};

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LookupCategory { Artist, Character, General }

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LookupTag {
    pub category: LookupCategory,
    pub query: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmptyArgs {}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PromptDraft {
    pub model: PromptModel,
    pub positive: String,
    /// Absent leaves the current negative prompt untouched; explicit empty clears it on approval.
    pub negative: Option<String>,
}

#[derive(Deserialize)]
#[serde(tag = "name", content = "arguments", rename_all = "snake_case", deny_unknown_fields)]
pub enum ToolCall {
    LookupTag(LookupTag),
    ReadSelectedPanel(EmptyArgs),
    SubmitPromptDraft(PromptDraft),
}

pub enum SelectedPanel<'a> {
    Sample { index: usize, dialogue: &'a Dialogue },
    Story { scene: usize, panel: usize, note: &'a str, version: i64 },
}

pub struct ToolContext<'a> {
    pub catalog: Option<&'a TagCatalog>,
    pub selected: Option<SelectedPanel<'a>>,
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ToolResult {
    Tags { matches: TagResponse },
    Panel { panel: usize, text: String, revision: u64 },
    StoryPanel { scene: usize, panel: usize, note: String, version: i64 },
    NeedsUserApproval { draft: PromptDraft },
}

fn prompt_draft_parameters() -> Value {
    json!({
        "type": "object", "additionalProperties": false, "required": ["model", "positive"],
        "properties": {
            "model": {"type": "string", "enum": ["anima", "novelai"]},
            "positive": {"type": "string", "minLength": 1, "maxLength": 16384},
            "negative": {"type": "string", "maxLength": 16384,
                "description": "省略保留现有负面提示词；明确传空字符串表示确认后清空。"}
        }
    })
}

pub fn tool_registry() -> Value {
    json!([
        {
            "name": "lookup_tag",
            "description": "查本地画师、角色或通用标签，只读，返回原名、别名和来源字段。",
            "parameters": {
                "type": "object", "additionalProperties": false, "required": ["category", "query"],
                "properties": {
                    "category": {"type": "string", "enum": ["artist", "character", "general"]},
                    "query": {"type": "string", "minLength": 1, "maxLength": 128}
                }
            }
        },
        {
            "name": "read_selected_panel",
            "description": "读当前分镜。示例格返回对白和格版本；自建分镜返回幕、格、备注和工作室版本。",
            "parameters": {"type": "object", "additionalProperties": false}
        },
        {
            "name": "submit_prompt_draft",
            "description": "提交用户待确认的正负提示词草稿；不会修改生成参数或出图。",
            "parameters": prompt_draft_parameters()
        }
    ])
}

pub fn dispatch(call: ToolCall, cx: ToolContext<'_>) -> Result<ToolResult, String> {
    match call {
        ToolCall::LookupTag(args) => {
            let query = args.query.trim();
            if query.is_empty() || query.chars().count() > 128 || query.chars().any(char::is_control) {
                return Err("标签查询需要 1–128 字的单行文本。".into());
            }
            let fallback;
            let catalog = if let Some(catalog) = cx.catalog {
                catalog
            } else {
                fallback = TagCatalog::with_bundled(&TagCatalog::default_path().map_err(|e| e.to_string())?)
                    .map_err(|e| e.to_string())?;
                &fallback
            };
            let category = match args.category {
                LookupCategory::Artist => TagCategory::Artist,
                LookupCategory::Character => TagCategory::Character,
                LookupCategory::General => TagCategory::General,
            };
            let matches = crate::agent::AgentTools::query_tags(catalog, TagQuery {
                operation: TagOperation::Search, text: query, category: Some(category), limit: 12,
            }).map_err(|error| error.to_string())?;
            Ok(ToolResult::Tags { matches })
        }
        ToolCall::ReadSelectedPanel(_) => {
            match cx.selected.ok_or("当前没有选中的漫画分镜。")? {
                SelectedPanel::Sample { index, dialogue } => Ok(ToolResult::Panel {
                    panel: index + 1, text: dialogue.text.clone(), revision: dialogue.revision,
                }),
                SelectedPanel::Story { scene, panel, note, version } => Ok(ToolResult::StoryPanel {
                    scene, panel, note: note.to_owned(), version,
                }),
            }
        }
        ToolCall::SubmitPromptDraft(mut draft) => {
            draft.positive = draft.positive.trim().to_owned();
            let valid = |s: &str| s.len() <= 16_384 && !s.chars().any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'));
            if draft.positive.is_empty() || !valid(&draft.positive) || draft.negative.as_deref().is_some_and(|s| !valid(s)) {
                return Err("提示词为空、包含无效字符或超过长度限制。".into());
            }
            Ok(ToolResult::NeedsUserApproval { draft })
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PromptTarget {
    pub model: Option<PromptModel>,
    pub positive: String,
    pub negative: String,
}

#[derive(Clone)]
pub struct PendingPrompt {
    baseline: PromptTarget,
    draft: PromptDraft,
}

impl PendingPrompt {
    pub fn prepare(draft: PromptDraft, baseline: PromptTarget) -> Result<Self, String> {
        let result = dispatch(ToolCall::SubmitPromptDraft(draft), ToolContext { catalog: None, selected: None })?;
        match result {
            ToolResult::NeedsUserApproval { draft } => Ok(Self { baseline, draft }),
            _ => unreachable!(),
        }
    }

    /// Called only by the host's explicit confirmation action, not by tool dispatch.
    pub fn approve(&self, current: &PromptTarget) -> Result<&PromptDraft, &'static str> {
        if current.model != Some(self.draft.model) {
            return Err("当前生图模型与草稿不同，请先选对模型。");
        }
        if &self.baseline != current {
            return Err("生成面板已更改。请重新预览后再应用，原提示词未覆盖。");
        }
        Ok(&self.draft)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn current() -> PromptTarget {
        PromptTarget { model: Some(PromptModel::Anima), positive: "old".into(), negative: "keep".into() }
    }

    #[test]
    fn advertised_tools_deserialize_and_forbid_mutating_calls() {
        let registry = tool_registry();
        let names: Vec<_> = registry.as_array().unwrap().iter().map(|v| v["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["lookup_tag", "read_selected_panel", "submit_prompt_draft"]);
        assert!(serde_json::from_value::<ToolCall>(json!({"name":"read_selected_panel","arguments":{}})).is_ok());
        assert!(serde_json::from_value::<ToolCall>(json!({"name":"read_selected_panel","arguments":{"panel":2}})).is_err());
        assert!(serde_json::from_value::<ToolCall>(json!({"name":"generate_image","arguments":{}})).is_err());
    }

    #[test]
    fn selected_panel_is_read_only_and_comes_from_host() {
        let source = Dialogue { text: "刚改过的对白".into(), revision: 7 };
        let call = ToolCall::ReadSelectedPanel(EmptyArgs {});
        let r = dispatch(call, ToolContext { catalog: None, selected: Some(SelectedPanel::Sample { index: 2, dialogue: &source }) }).unwrap();
        assert!(matches!(r, ToolResult::Panel { panel: 3, revision: 7, .. }));
        assert_eq!(source.text, "刚改过的对白");
    }

    #[test]
    fn a_proposal_never_overwrites_newer_edits_and_does_not_clear_unspecified_negative() {
        let c = current();
        let draft = PromptDraft { model: PromptModel::Anima, positive: "new".into(), negative: None };
        let p = PendingPrompt::prepare(draft, c.clone()).unwrap();
        assert_eq!(p.approve(&c).unwrap().negative, None);
        assert!(p.approve(&PromptTarget { positive: "manual".into(), ..c.clone() }).is_err());
        assert!(p.approve(&PromptTarget { model: Some(PromptModel::NovelAi), ..c }).is_err());
    }
}
