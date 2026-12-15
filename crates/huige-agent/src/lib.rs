//! Creation tasks: build scoped input, call a provider, and return unwritten proposals.
pub mod creation_task;
pub mod proposal_recovery;
use huige_core::scene_plan::{ScenePlan, SceneSnapshot};
use huige_provider::{ChatCompletions, TextProvider};
use serde::Deserialize;
use serde_json::json;
use std::io;

const MAX_TASK: usize = 4_000;
const MAX_CONTEXT: usize = 48_000;
const SYSTEM: &str = include_str!("../prompts/scene-planner.zh-CN.md");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Proposal { panels: Vec<Panel> }
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Panel { note: String }

pub fn parse_proposal(snapshot: SceneSnapshot, text: &str) -> io::Result<ScenePlan> {
    let text = text.trim();
    // Some local chat models fence an otherwise valid JSON response.
    let text = text.strip_prefix("```json").or_else(|| text.strip_prefix("```"))
        .and_then(|body| body.strip_suffix("```")).unwrap_or(text).trim();
    let Proposal { panels } = serde_json::from_str(text).map_err(|_| invalid("模型没有返回有效的分镜提案，请重试"))?;
    ScenePlan::new(snapshot, panels.into_iter().map(|p| p.note).collect())
}

pub fn request_api_plan(snapshot: SceneSnapshot, base: &str, key: &str, model: &str, task: &str)
    -> io::Result<ScenePlan>
{
    plan_scene(snapshot,&ChatCompletions::new(base,key)?,model,task)
}

pub fn plan_scene(snapshot: SceneSnapshot, provider: &dyn TextProvider, model: &str, task: &str)
    -> io::Result<ScenePlan>
{
    let model = model.trim();
    let task = task.trim();
    if model.is_empty() || model.len() > 160 || model.chars().any(char::is_control) {
        return Err(invalid("请填写有效的对话模型 ID"));
    }
    if task.is_empty() || task.chars().count() > MAX_TASK {
        return Err(invalid("请填写创作任务（最多 4000 字）"));
    }
    let payload = json!({
        "scene_number": snapshot.scene_number(),
        "existing_notes": snapshot.notes(),
        "task":task,
    }).to_string();
    if payload.len() > MAX_CONTEXT { return Err(invalid("这一幕备注过长；请缩短备注后再试")); }
    parse_proposal(snapshot,&provider.complete(model,SYSTEM,&payload)?)
}

fn invalid(message: &'static str) -> io::Error { io::Error::new(io::ErrorKind::InvalidInput, message) }

#[cfg(test)]
mod tests {
    use super::*;
    use huige_core::storyboard::Storyboard;

    #[test]
    fn only_structured_new_notes_are_accepted_and_never_written_by_the_model() {
        let mut board = Storyboard::default();
        board.add_scene().unwrap();
        board.add_scene().unwrap();
        board.set_note(0,0,"原对白不能动".into()).unwrap();
        board.set_note(1,0,"另一个场景".into()).unwrap();
        let before = board.clone();
        let snapshot = board.scene_snapshot(0).unwrap();
        assert!(parse_proposal(snapshot.clone(),r#"{"panels":[{"note":"近景","overwrite":true}]}"#).is_err());
        let plan = parse_proposal(snapshot,r#"{"panels":[{"note":"近景"},{"note":"车灯扫过"}]}"#).unwrap();
        assert_eq!(board, before);
        let receipt = board.apply_scene_plan(&plan).unwrap();
        assert_eq!(board.scenes()[0].panels, ["原对白不能动","近景","车灯扫过"]);
        assert!(board.apply_scene_plan(&plan).is_err());
        board.set_note(1,0,"用户编辑了别的幕".into()).unwrap();
        board.undo_scene_plan(&receipt).unwrap();
        assert_eq!(board.scenes()[0].panels, ["原对白不能动"]);
        assert_eq!(board.scenes()[1].panels, ["用户编辑了别的幕"]);
        let receipt = board.apply_scene_plan(&plan).unwrap();
        board.set_note(0,1,"用户随后改了分镜".into()).unwrap();
        assert!(board.undo_scene_plan(&receipt).is_err());
        assert_eq!(board.scenes()[0].panels[1],"用户随后改了分镜");
    }

    #[test]
    fn confirmed_plan_and_undo_round_trip_through_sqlite() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("draft.sqlite");
        let empty = Storyboard::default();
        let mut started = empty.clone();
        started.add_scene().unwrap();
        started.save(&path,&empty).unwrap();
        let plan = parse_proposal(started.scene_snapshot(0).unwrap(),r#"{"panels":[{"note":"窗外下雨"}]}"#).unwrap();
        let mut applied = started.clone();
        let receipt = applied.apply_scene_plan(&plan).unwrap();
        applied.save(&path,&started).unwrap();
        let mut restored = Storyboard::load(&path).unwrap();
        assert_eq!(restored.scenes()[0].panels,["","窗外下雨"]);
        restored.undo_scene_plan(&receipt).unwrap();
        assert!(restored.save(&path,&started).is_err());
        restored.save(&path,&applied).unwrap();
        assert_eq!(Storyboard::load(&path).unwrap(),started);
    }

    #[test]
    fn passes_only_current_scene_and_keeps_proposal_unwritten() {
        struct MockProvider;
        impl TextProvider for MockProvider {
            fn complete(&self,model: &str,system: &str,input: &str) -> io::Result<String> {
                assert_eq!(model,"model-x");
                assert!(system.contains("分镜规划"));
                assert!(input.contains("只发送这一幕"));
                assert!(!input.contains("另一幕不外发"));
                Ok(r#"{"panels":[{"note":"推近到车门"}]}"#.into())
            }
        }
        let mut board = Storyboard::default();
        board.add_scene().unwrap();
        board.add_scene().unwrap();
        board.set_note(0,0,"只发送这一幕".into()).unwrap();
        board.set_note(1,0,"另一幕不外发".into()).unwrap();
        let snapshot = board.scene_snapshot(0).unwrap();
        let plan = plan_scene(snapshot,&MockProvider,"model-x","给一个近景").unwrap();
        assert_eq!(plan.additions(),["推近到车门"]);
        assert_eq!(board.scenes()[0].panels.len(),1);
    }
}
