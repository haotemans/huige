//! Local storyboard outline. Sample-page artwork/dialogue are separate from user drafts.
use serde::{Deserialize, Serialize};
use rusqlite::{Connection, OptionalExtension, params};
use crate::panel_canvas::PanelCanvas;
use std::{collections::BTreeMap, io, path::Path};

pub(crate) const MAX_SCENES: usize = 100;
pub(crate) const MAX_PANELS: usize = 100;
pub(crate) const MAX_NOTE: usize = 8_000;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Storyboard {
    scenes: Vec<Scene>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scene {
    pub panels: Vec<String>,
    #[serde(default,skip_serializing_if="BTreeMap::is_empty")]
    canvases: BTreeMap<usize,PanelCanvas>,
}

impl Storyboard {
    pub fn scenes(&self) -> &[Scene] { &self.scenes }

    pub fn add_scene(&mut self) -> io::Result<(usize, usize)> {
        if self.scenes.len() >= MAX_SCENES { return Err(invalid("已达到幕数上限")); }
        let index = self.scenes.len();
        self.scenes.push(Scene { panels: vec![String::new()], canvases:BTreeMap::new() });
        Ok((index, 0))
    }

    pub fn add_panel(&mut self, scene: usize) -> io::Result<(usize, usize)> {
        let panels = &mut self.scenes.get_mut(scene).ok_or_else(|| invalid("找不到这一幕"))?.panels;
        if panels.len() >= MAX_PANELS { return Err(invalid("已达到单幕分镜上限")); }
        let index = panels.len();
        panels.push(String::new());
        Ok((scene, index))
    }

    pub fn set_note(&mut self, scene: usize, panel: usize, value: String) -> io::Result<()> {
        if value.chars().count() > MAX_NOTE { return Err(invalid("分镜备注不能超过 8000 字")); }
        let target = self.scenes.get_mut(scene).and_then(|s| s.panels.get_mut(panel));
        *target.ok_or_else(|| invalid("找不到这个分镜"))? = value;
        Ok(())
    }

    pub fn panel_canvas(&self,s:usize,p:usize) -> io::Result<PanelCanvas> {
        let scene=self.scenes.get(s).filter(|scene|p<scene.panels.len()).ok_or_else(||invalid("找不到这个分镜"))?;
        Ok(scene.canvases.get(&p).cloned().unwrap_or_default())
    }
    pub fn set_panel_canvas(&mut self,s:usize,p:usize,canvas:PanelCanvas) -> io::Result<()> {
        canvas.validate()?;
        let scene=self.scenes.get_mut(s).filter(|scene|p<scene.panels.len()).ok_or_else(||invalid("找不到这个分镜"))?;
        scene.canvases.insert(p,canvas);
        Ok(())
    }

    pub fn scene_snapshot(&self, index: usize) -> io::Result<crate::scene_plan::SceneSnapshot> {
        let scene = self.scenes.get(index).ok_or_else(|| invalid("找不到这一幕"))?;
        Ok(crate::scene_plan::SceneSnapshot { index, notes: scene.panels.clone(), canvases:scene.canvases.clone() })
    }

    pub fn apply_scene_plan(&mut self, plan: &crate::scene_plan::ScenePlan)
        -> io::Result<crate::scene_plan::ScenePlanReceipt>
    {
        let scene = self.scenes.get_mut(plan.source.index).ok_or_else(|| invalid("找不到提案对应的幕"))?;
        if scene.panels != plan.source.notes || scene.canvases != plan.source.canvases || scene.panels.len() + plan.additions.len() > MAX_PANELS {
            return Err(invalid("这一幕已修改，请重新生成提案"));
        }
        let start=scene.panels.len();
        scene.panels.extend(plan.additions.iter().cloned());
        scene.canvases.extend(plan.drawings.iter().cloned().enumerate().map(|(i,c)|(start+i,c)));
        Ok(crate::scene_plan::ScenePlanReceipt(plan.clone()))
    }

    pub fn undo_scene_plan(&mut self, receipt: &crate::scene_plan::ScenePlanReceipt) -> io::Result<()> {
        let plan = receipt.plan();
        let scene = self.scenes.get_mut(plan.source.index).ok_or_else(|| invalid("找不到要撤销的幕"))?;
        let length = plan.source.notes.len();
        let mut expected_canvases=plan.source.canvases.clone();
        expected_canvases.extend(plan.drawings.iter().cloned().enumerate().map(|(i,c)|(length+i,c)));
        if scene.canvases!=expected_canvases || scene.panels.len() != length + plan.additions.len() ||
            scene.panels.get(..length) != Some(plan.source.notes.as_slice()) ||
            scene.panels.get(length..) != Some(plan.additions.as_slice()) {
            return Err(invalid("本幕已被修改，不会撤销以免覆盖新内容"));
        }
        scene.panels.truncate(length);
        scene.canvases.retain(|p,_|*p<length);
        Ok(())
    }

    pub fn load(path: &Path) -> io::Result<Self> {
        if !path.try_exists()? { return Ok(Self::default()); }
        let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(db_error)?;
        Self::read(&db)
    }

    pub(crate) fn read(db: &Connection) -> io::Result<Self> {
        let value: Option<String> = db.query_row("SELECT payload FROM storyboard WHERE id = 1", [], |r| r.get(0))
            .optional().map_err(db_error)?;
        let Some(value) = value else { return Ok(Self::default()); };
        let result: Self = serde_json::from_str(&value).map_err(io::Error::other)?;
        if result.scenes.len() > MAX_SCENES || result.scenes.iter().any(|scene| {
            scene.panels.is_empty() || scene.panels.len() > MAX_PANELS ||
                scene.panels.iter().any(|note| note.chars().count() > MAX_NOTE) ||
                scene.canvases.iter().any(|(&p,c)|p>=scene.panels.len()||c.validate().is_err())
        }) {
            return Err(invalid("分镜草稿格式无效"));
        }
        Ok(result)
    }

    pub fn save(&self, path: &Path, expected: &Self) -> io::Result<()> {
        crate::sync::Store::open(path)?.save_board(expected,self,crate::sync::Origin::Gui)
    }

    pub(crate) fn write(&self,tx:&Connection)->io::Result<()> {
        tx.execute("INSERT INTO storyboard (id, payload) VALUES (1, ?1) ON CONFLICT(id) DO UPDATE SET payload=excluded.payload",
            params![serde_json::to_string(self).map_err(io::Error::other)?]).map_err(db_error)?;
        Ok(())
    }

}
fn db_error(error: rusqlite::Error) -> io::Error { io::Error::other(error) }
fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn new_scene_and_panel_notes_round_trip_in_order() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("projects/storyboard.sqlite");
        let mut board = Storyboard::load(&path).unwrap();
        assert_eq!(board.add_scene().unwrap(), (0, 0));
        assert_eq!(board.add_panel(0).unwrap(), (0, 1));
        assert_eq!(board.add_scene().unwrap(), (1, 0));
        board.set_note(0, 1, "拉远\n末班车进站。".into()).unwrap();
        board.set_note(1, 0, "雨夜".into()).unwrap();
        board.save(&path, &Storyboard::default()).unwrap();
        let previous = board.clone();
        board.set_note(1, 0, "雨停".into()).unwrap();
        board.save(&path, &previous).unwrap();
        assert!(previous.save(&path, &previous).is_err());
        assert_eq!(Storyboard::load(&path).unwrap(), board);
        assert_eq!(board.scenes()[0].panels, ["", "拉远\n末班车进站。"]);
        assert!(board.set_note(9, 0, "错误".into()).is_err());
    }
    #[test]
    fn malformed_file_is_not_treated_as_empty() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("storyboard.sqlite");
        std::fs::write(&path, b"{bad").unwrap();
        assert!(Storyboard::load(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"{bad");
    }
}
