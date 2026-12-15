//! Typed scene proposals and receipts used by any host. No network.
use crate::storyboard::{MAX_NOTE, MAX_PANELS, MAX_SCENES};
use std::{collections::BTreeMap,io};
use crate::panel_canvas::PanelCanvas;

const MAX_NEW: usize = 12;
const MAX_DETAIL: usize = 1_500;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SceneSnapshot {
    pub(crate) index: usize,
    pub(crate) notes: Vec<String>,
    pub(crate) canvases: BTreeMap<usize,PanelCanvas>,
}
impl SceneSnapshot {
    pub fn validate(&self) -> io::Result<()> {
        if self.index >= MAX_SCENES || self.notes.is_empty() || self.notes.len() > MAX_PANELS
            || self.notes.iter().any(|note| note.chars().count() > MAX_NOTE)
            || self.canvases.keys().any(|&panel| panel >= self.notes.len())
        {
            return Err(io::Error::other("分镜快照无效"));
        }
        for canvas in self.canvases.values() { canvas.validate()?; }
        Ok(())
    }
    pub fn scene_number(&self) -> usize { self.index + 1 }
    pub fn existing_count(&self) -> usize { self.notes.len() }
    pub fn notes(&self) -> &[String] { &self.notes }
    pub fn dialogue_in(&self,panel:usize)->&[crate::panel_canvas::TextBox] {
        self.canvases.get(&panel).map_or(&[],|canvas|canvas.boxes.as_slice())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScenePlan {
    pub(crate) source: SceneSnapshot,
    pub(crate) additions: Vec<String>,
    pub(crate) drawings: Vec<PanelCanvas>,
}
impl ScenePlan {
    pub fn new(source: SceneSnapshot, proposed: Vec<String>) -> io::Result<Self> {
        if proposed.is_empty() || proposed.len() > MAX_NEW || source.notes.len() + proposed.len() > MAX_PANELS {
            return Err(io::Error::other("须提出 1–12 个新分镜，且不得超过本幕容量"));
        }
        let mut additions = Vec::with_capacity(proposed.len());
        for item in proposed {
            let note = item.trim();
            if note.is_empty() || note.chars().count() > MAX_DETAIL ||
                note.chars().any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t')) {
                return Err(io::Error::other("分镜备注为空、过长或包含无效字符"));
            }
            additions.push(note.to_owned());
        }
        Ok(Self { source, additions, drawings: Vec::new() })
    }

    pub fn with_drawings(mut self, drawings: Vec<PanelCanvas>) -> io::Result<Self> {
        if drawings.len()!=self.additions.len() { return Err(io::Error::other("分镜与画布数量不一致")); }
        for drawing in &drawings { drawing.validate()?; }
        self.drawings=drawings;
        Ok(self)
    }
    pub fn drawings(&self) -> &[PanelCanvas] { &self.drawings }
    pub fn source(&self) -> &SceneSnapshot { &self.source }
    pub fn additions(&self) -> &[String] { &self.additions }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScenePlanReceipt(pub(crate) ScenePlan);
impl ScenePlanReceipt {
    pub fn plan(&self) -> &ScenePlan { &self.0 }
}

