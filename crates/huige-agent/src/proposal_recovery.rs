//! Persist only the preview and its comparison baseline, never provider context or credentials.
use crate::creation_task::{IllustrationSnapshot, TaskDraft, TaskResult};
use huige_core::{
    panel_canvas::PanelCanvas,
    scene_plan::{ScenePlan, SceneSnapshot},
    skills::Dialogue,
};
use serde::{Deserialize, Serialize};
use std::io;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Archive {
    version: u32,
    preview: Preview,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Preview {
    Dialogue {
        panel: usize,
        before: Dialogue,
        text: String,
    },
    Note {
        before: SceneSnapshot,
        panel: usize,
        text: String,
    },
    Comic {
        before: SceneSnapshot,
        notes: Vec<String>,
        drawings: Vec<PanelCanvas>,
    },
    Illustration {
        before: IllustrationSnapshot,
        positive: String,
        negative: Option<String>,
    },
}

fn invalid() -> io::Error {
    io::Error::other("无法恢复无效或不兼容的提案")
}

fn valid_text(text: &str, max_bytes: usize) -> bool {
    text.len() <= max_bytes
        && !text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
}

pub fn encode(result: &TaskResult) -> io::Result<String> {
    let preview = match &result.draft {
        TaskDraft::Reply(_) => return Err(invalid()),
        TaskDraft::Dialogue {
            panel,
            before,
            text,
        } => Preview::Dialogue {
            panel: *panel,
            before: before.clone(),
            text: text.clone(),
        },
        TaskDraft::Note {
            before,
            panel,
            text,
        } => Preview::Note {
            before: before.clone(),
            panel: *panel,
            text: text.clone(),
        },
        TaskDraft::Comic(plan) => Preview::Comic {
            before: plan.source().clone(),
            notes: plan.additions().to_vec(),
            drawings: plan.drawings().to_vec(),
        },
        TaskDraft::Illustration {
            before,
            positive,
            negative,
        } => Preview::Illustration {
            before: before.clone(),
            positive: positive.clone(),
            negative: negative.clone(),
        },
    };
    Ok(serde_json::to_string(&Archive {
        version: 1,
        preview,
    })?)
}

pub fn decode(payload: &str) -> io::Result<TaskResult> {
    let archive: Archive = serde_json::from_str(payload)?;
    if archive.version != 1 {
        return Err(invalid());
    }
    let draft = match archive.preview {
        Preview::Dialogue {
            panel,
            before,
            text,
        } if (1..=4).contains(&panel) && valid_text(&text, 16_384) => TaskDraft::Dialogue {
            panel,
            before,
            text,
        },
        Preview::Note {
            before,
            panel,
            text,
        } => {
            before.validate()?;
            if !(1..=before.existing_count()).contains(&panel)
                || text.chars().count() > 8_000
                || !valid_text(&text, 32_000)
            {
                return Err(invalid());
            }
            TaskDraft::Note {
                before,
                panel,
                text,
            }
        }
        Preview::Comic {
            before,
            notes,
            drawings,
        } => {
            before.validate()?;
            let plan = ScenePlan::new(before, notes)?;
            TaskDraft::Comic(if drawings.is_empty() {
                plan
            } else {
                plan.with_drawings(drawings)?
            })
        }
        Preview::Illustration {
            before,
            positive,
            negative,
        } if !positive.trim().is_empty()
            && valid_text(&positive, 16_384)
            && negative.as_deref().is_none_or(|v| valid_text(v, 16_384)) =>
        {
            TaskDraft::Illustration {
                before,
                positive,
                negative,
            }
        }
        _ => return Err(invalid()),
    };
    Ok(TaskResult {
        draft,
        steps: vec!["已从本地恢复待确认提案"],
        plan: vec![],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use huige_core::{creation_journal, storyboard::Storyboard};

    #[test]
    fn recovers_only_preview_after_reopen_and_rejects_modified_scene() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("agent/creation-session.sqlite");
        let mut board = Storyboard::default();
        board.add_scene()?;
        board.set_note(0, 0, "保留第一格".into())?;
        let before = board.scene_snapshot(0)?;
        let plan = ScenePlan::new(before.clone(), vec!["下一格".into()])?
            .with_drawings(vec![PanelCanvas::default()])?;
        let reply = TaskResult {
            draft: TaskDraft::Comic(plan.clone()),
            steps: vec!["临时工具记录"],
            plan: vec!["临时计划".into()],
        };
        let stored = encode(&reply)?;
        assert!(!stored.contains("临时"));
        let id = creation_journal::replace_pending(&path, None, Some(&stored))?;
        drop(reply);
        assert!(creation_journal::load(&path)?.is_empty());
        let saved = creation_journal::load_pending(&path)?.unwrap();
        assert_eq!(Some(saved.id), id);
        let TaskDraft::Comic(restored) = decode(&saved.payload)?.draft else {
            panic!("wrong kind")
        };
        assert_eq!(restored, plan);
        assert_eq!(board.scene_snapshot(0)?, before); // Reopening is read-only.
        let mut changed = board.clone();
        changed.set_note(0, 0, "人工改稿".into())?;
        assert!(changed.apply_scene_plan(&restored).is_err());
        assert_eq!(changed.scenes()[0].panels, ["人工改稿"]);
        creation_journal::replace_pending(&path, id, None)?;
        board.apply_scene_plan(&restored)?;
        assert_eq!(board.scenes()[0].panels, ["保留第一格", "下一格"]);
        assert!(creation_journal::load_pending(&path)?.is_none());
        assert!(creation_journal::replace_pending(&path, id, None).is_err());
        Ok(())
    }

    #[test]
    fn invalid_note_index_future_version_and_chat_reply_do_not_restore() -> io::Result<()> {
        let mut board = Storyboard::default();
        board.add_scene()?;
        let preview = |panel| TaskResult {
            draft: TaskDraft::Note {
                before: board.scene_snapshot(0).unwrap(),
                panel,
                text: "备注".into(),
            },
            steps: vec![],
            plan: vec![],
        };
        assert!(decode(&encode(&preview(0))?).is_err());
        let note = encode(&preview(1))?;
        assert!(decode(&note.replacen("\"version\":1", "\"version\":2", 1)).is_err());
        assert!(matches!(
            decode(&note)?.draft,
            TaskDraft::Note { panel: 1, .. }
        ));
        assert!(
            encode(&TaskResult {
                draft: TaskDraft::Reply("对话".into()),
                steps: vec![],
                plan: vec![]
            })
            .is_err()
        );
        Ok(())
    }
}
