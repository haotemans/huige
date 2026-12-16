//! Local chapter ordering over a reviewed, immutable legacy storyboard.
//! Chapter order must never be used as the one-based scene number for edits.
use super::Storyboard;
use crate::{
    project::{ProjectKind, ProjectScope, valid_id},
    scene_plan::SceneSnapshot,
    sync::{Snapshot, Store},
};
use std::{
    collections::HashSet,
    io::{Error, ErrorKind, Result},
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Chapter {
    pub id: String,
    pub title: String,
    /// IDs in reading order, not necessarily the legacy SQLite order.
    pub scene_ids: Vec<String>,
}

fn invalid() -> Error {
    Error::new(ErrorKind::InvalidInput, "章节或幕标识无效、重复或缺失")
}

fn stale() -> Error {
    Error::new(ErrorKind::InvalidData, "工作室或分镜已改变，请重新核对幕标识")
}

fn denied() -> Error {
    Error::new(ErrorKind::PermissionDenied, "当前漫画项目或会话不可用")
}

fn validate(ids: &[String], chapters: &[Chapter]) -> Result<()> {
    if chapters.len() > ids.len() || ids.iter().any(|id| !valid_id(id)) {
        return Err(invalid());
    }
    let mut remaining: HashSet<_> = ids.iter().collect();
    if remaining.len() != ids.len() {
        return Err(invalid());
    }
    let mut chapter_ids = HashSet::new();
    for chapter in chapters {
        if !valid_id(&chapter.id)
            || !chapter_ids.insert(&chapter.id)
            || chapter.title.len() > 512
            || chapter.title.trim().is_empty()
            || chapter.title.chars().any(char::is_control)
            || chapter.scene_ids.is_empty()
            || chapter.scene_ids.len() > remaining.len()
            || chapter.scene_ids.iter().any(|id| !valid_id(id) || !remaining.remove(id))
        {
            return Err(invalid());
        }
    }
    if !remaining.is_empty() {
        return Err(invalid());
    }
    Ok(())
}

/// Ephemeral trusted-host state. Neither the scope nor these IDs grant access.
/// The borrowed store prevents accidental reuse against a different data root.
pub struct StoryOutline<'db> {
    store: &'db Store,
    scope: ProjectScope,
    version: i64,
    board: Storyboard,
    ids: Vec<String>,
    chapters: Vec<Chapter>,
}

impl<'db> StoryOutline<'db> {
    /// The host must have authorized this studio and assigned IDs explicitly
    /// in the exact order of the reviewed board. No content-based matching.
    pub fn bind(
        store: &'db Store,
        scope: &ProjectScope,
        reviewed: &Snapshot,
        ids_in_board_order: Vec<String>,
        chapters: Vec<Chapter>,
    ) -> Result<Self> {
        if scope.kind() != ProjectKind::Comic {
            return Err(denied());
        }
        let live = store.snapshot()?;
        if live.version != reviewed.version || live.board != reviewed.board {
            return Err(stale());
        }
        if ids_in_board_order.len() != live.board.scenes().len() {
            return Err(invalid());
        }
        validate(&ids_in_board_order, &chapters)?;
        Ok(Self {
            store,
            scope: scope.clone(),
            version: live.version,
            board: live.board,
            ids: ids_in_board_order,
            chapters,
        })
    }

    /// One consistency check for an entire read, not one database load per
    /// chapter or scene. Discard the view on any session or version change.
    pub fn view(&self, active: &ProjectScope) -> Result<OutlineView<'_>> {
        if active != &self.scope {
            return Err(denied());
        }
        let live = self.store.snapshot()?;
        if live.version != self.version || live.board != self.board {
            return Err(stale());
        }
        let selected_scene_id = live.selected_story_note().map(|(scene, _, _)| self.ids[scene - 1].as_str());
        Ok(OutlineView {
            version: self.version,
            chapters: &self.chapters,
            selected_scene_id,
            board: &self.board,
            ids: &self.ids,
        })
    }

    /// Change the local reading order only. A rejected grouping leaves the
    /// previous chapters intact. No studio event or edit to undo.
    pub fn regroup(&mut self, active: &ProjectScope, chapters: Vec<Chapter>) -> Result<()> {
        self.view(active)?;
        validate(&self.ids, &chapters)?;
        self.chapters = chapters;
        Ok(())
    }
}

/// Point-in-time view, not a grant to execute or edit. A subsequent approved
/// command must still use this exact version on the same studio.
pub struct OutlineView<'a> {
    pub version: i64,
    pub chapters: &'a [Chapter],
    pub selected_scene_id: Option<&'a str>,
    board: &'a Storyboard,
    ids: &'a [String],
}

impl OutlineView<'_> {
    /// Reuse the original snapshot type, including dialogue and canvases.
    pub fn scene(&self, scene_id: &str) -> Result<SceneSnapshot> {
        let index = self
            .ids
            .iter()
            .position(|id| id == scene_id)
            .ok_or_else(|| Error::new(ErrorKind::NotFound, "当前大纲没有该幕"))?;
        self.board.scene_snapshot(index)
    }
}
