//! One local studio per data root. Version is both the optimistic lock and event cursor.
//! The storyboard table remains readable by the original project loader.
pub const SAMPLE: [&str; 4] = [
    "末班车快到了。",
    "你确定是这里？",
    "我记得这一站。",
    "走吧，灯还亮着。",
];
use crate::{
    skills::{Dialogue, DialogueBook},
    storage::LocalStore,
    storyboard::Storyboard,
};
use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};

mod comic_approval;
pub mod generation;
mod migrations;
mod prompt;
mod prompt_history;
pub mod prompt_recovery;
pub use comic_approval::{ComicNoteApproval, ComicNotePreview};
pub use prompt::{PromptChanges, PromptEvent, PromptPatch, PromptSnapshot};
pub use prompt_history::{PromptRevision, RevisionText};
use serde::{Deserialize, Serialize};
use std::{
    io::{Error, Result},
    path::Path,
};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct TextState {
    pub positive: String,
    pub negative: String,
    pub dialogues: DialogueBook,
    pub selected: Option<Selection>,
}
impl Default for TextState {
    fn default() -> Self {
        Self {
            positive: "1girl, masterpiece, best quality".into(),
            negative: String::new(),
            dialogues: DialogueBook::new(SAMPLE),
            selected: None,
        }
    }
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Selection {
    pub scene: Option<usize>,
    pub panel: usize,
}
#[derive(Debug, Serialize)]
pub struct Snapshot {
    pub version: i64,
    pub text: TextState,
    pub board: Storyboard,
}
impl Snapshot {
    pub fn selected_story_note(&self) -> Option<(usize, usize, &str)> {
        let selection = self.text.selected?;
        let scene = selection.scene?;
        let note = self
            .board
            .scenes()
            .get(scene.checked_sub(1)?)?
            .panels
            .get(selection.panel.checked_sub(1)?)?;
        Some((scene, selection.panel, note))
    }
    pub fn selected(&self) -> Option<(usize, Dialogue)> {
        let s = self.text.selected?;
        let p = s.panel.checked_sub(1)?;
        let dialogue = match s.scene {
            None => self.text.dialogues.inspect(p).ok()?.clone(),
            Some(n) => Dialogue {
                text: self
                    .board
                    .scenes()
                    .get(n.checked_sub(1)?)?
                    .panels
                    .get(p)?
                    .clone(),
                revision: self.version as u64,
            },
        };
        Some((p, dialogue))
    }
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    Gui,
    Cli,
    Agent,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    Prompt {
        positive: String,
        negative: String,
    },
    Dialogue {
        panel: usize,
        text: String,
    },
    Note {
        scene: usize,
        panel: usize,
        text: String,
    },
    AddScene,
    AddPanel {
        scene: usize,
    },
    Select {
        selected: Option<Selection>,
    },
    Undo,
    /// Undo only the named event, and only if it is still at the top of the undo stack.
    UndoRevision {
        version: i64,
    },
}
#[derive(Debug, Serialize, Deserialize)]
pub struct Event {
    pub version: i64,
    pub origin: Origin,
    pub change: Change,
    pub undo_of: Option<i64>,
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Change {
    Edit(Command),
    Board(Storyboard),
}
pub struct Store(Connection);
fn invalid() -> Error {
    Error::other("无效的分镜编号")
}
fn index(n: usize) -> Result<usize> {
    n.checked_sub(1).ok_or_else(invalid)
}
fn conflict() -> Error {
    Error::other("版本冲突，请刷新快照后重试")
}
impl Store {
    pub fn local() -> Result<Self> {
        let root = LocalStore::default_root().ok_or_else(|| Error::other("找不到本地数据目录"))?;
        Self::open(&root.join("projects/storyboard.sqlite"))
    }
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut db = Connection::open(path).map_err(Error::other)?;
        db.busy_timeout(std::time::Duration::from_millis(250))
            .map_err(Error::other)?;
        migrations::ensure(&mut db)?;
        Ok(Self(db))
    }
    fn version(db: &Connection) -> Result<i64> {
        db.query_row("SELECT coalesce(max(version),0) FROM events", [], |r| {
            r.get(0)
        })
        .map_err(Error::other)
    }
    pub fn changed(&self, version: i64) -> Result<bool> {
        Ok(Self::version(&self.0)? != version)
    }
    fn read_text(db: &Connection) -> Result<TextState> {
        let raw: Option<String> = db
            .query_row("SELECT payload FROM studio WHERE id=1", [], |r| r.get(0))
            .optional()
            .map_err(Error::other)?;
        let text = raw
            .map(|s| serde_json::from_str(&s))
            .transpose()?
            .unwrap_or_default();
        Ok(text)
    }
    fn read(db: &Connection) -> Result<Snapshot> {
        Ok(Snapshot {
            version: Self::version(db)?,
            text: Self::read_text(db)?,
            board: Storyboard::read(db)?,
        })
    }
    pub fn snapshot(&self) -> Result<Snapshot> {
        let tx = self.0.unchecked_transaction().map_err(Error::other)?;
        Self::read(&tx)
    }
    /// Read up to 128 committed events, strictly after the supplied cursor.
    pub fn events(&self, after: i64) -> Result<Vec<Event>> {
        let mut page = Vec::new();
        Self::visit_events(&self.0, after, |event| page.push(event))?;
        Ok(page)
    }
    /// Project one row at a time. Prompt-only observers should not retain up to
    /// 128 complete, unrelated storyboard replacements while catching up.
    fn visit_events(db: &Connection, after: i64, mut visit: impl FnMut(Event)) -> Result<()> {
        let mut stmt = db
            .prepare("SELECT version,event FROM events WHERE version>? ORDER BY version LIMIT 128")
            .map_err(Error::other)?;
        let mut rows = stmt.query([after]).map_err(Error::other)?;
        while let Some(row) = rows.next().map_err(Error::other)? {
            let version: i64 = row.get(0).map_err(Error::other)?;
            let raw: String = row.get(1).map_err(Error::other)?;
            let event: Event = serde_json::from_str(&raw)?;
            if version != event.version {
                return Err(Error::new(
                    std::io::ErrorKind::InvalidData,
                    "工作室事件版本与游标不一致",
                ));
            }
            visit(event);
        }
        Ok(())
    }
    pub fn replace_board(
        &mut self,
        version: i64,
        next: Storyboard,
        origin: Origin,
    ) -> Result<Snapshot> {
        self.commit(Some(version), None, Change::Board(next), origin)
    }
    pub(crate) fn save_board(
        &mut self,
        expected: &Storyboard,
        next: &Storyboard,
        origin: Origin,
    ) -> Result<()> {
        self.commit(None, Some(expected), Change::Board(next.clone()), origin)
            .map(|_| ())
    }
    pub fn apply(&mut self, version: i64, cmd: Command, origin: Origin) -> Result<Snapshot> {
        self.commit(Some(version), None, Change::Edit(cmd), origin)
    }
    fn commit(
        &mut self,
        version: Option<i64>,
        expected: Option<&Storyboard>,
        change: Change,
        origin: Origin,
    ) -> Result<Snapshot> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(Error::other)?;
        let state = Self::commit_inside(&tx, version, expected, change, origin)?;
        tx.commit().map_err(Error::other)?;
        Ok(state)
    }

    fn undo_entry(db: &Connection, text: &TextState) -> Result<Option<(i64, Change)>> {
        let row: Option<(i64, String, String)> = db
            .query_row(
                "SELECT version,event,inverse FROM events WHERE inverse IS NOT NULL ORDER BY version DESC LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(Error::other)?;
        let Some((version, raw, undo)) = row else {
            return Ok(None);
        };
        let invalid = || {
            Error::new(
                std::io::ErrorKind::InvalidData,
                "撤销记录与原始修改或当前文本不一致",
            )
        };
        let event: Event = serde_json::from_str(&raw).map_err(|_| invalid())?;
        let inverse: Change = serde_json::from_str(&undo).map_err(|_| invalid())?;
        if version <= 0 || event.version != version || event.undo_of.is_some() {
            return Err(invalid());
        }
        // No other prompt may have become effective since the top live prompt
        // event. Later selection-only events and completed undos are allowed.
        use Change::Edit;
        use Command::Prompt;
        match (&event.change, &inverse) {
            (
                Edit(Prompt { positive, negative }),
                Edit(Prompt {
                    positive: before_positive,
                    negative: before_negative,
                }),
            ) if positive == &text.positive
                && negative == &text.negative
                && (positive, negative) != (before_positive, before_negative) => {}
            (Edit(Prompt { .. }), _) | (_, Edit(Prompt { .. })) => return Err(invalid()),
            _ => {}
        }
        Ok(Some((version, inverse)))
    }

    fn commit_inside(
        tx: &Transaction<'_>,
        version: Option<i64>,
        expected: Option<&Storyboard>,
        mut change: Change,
        origin: Origin,
    ) -> Result<Snapshot> {
        let mut state = Self::read(tx)?;
        if version.is_some_and(|v| v != state.version)
            || expected.is_some_and(|b| b != &state.board)
        {
            return Err(conflict());
        }
        let mut undo_of = None;
        if let Change::Edit(Command::Undo | Command::UndoRevision { .. }) = &change {
            let target = match &change {
                Change::Edit(Command::UndoRevision { version }) => Some(*version),
                _ => None,
            };
            let (id, inverse) = Self::undo_entry(tx, &state.text)?
                .ok_or_else(|| Error::other("没有可撤销的修改"))?;
            if target.is_some_and(|target| target != id) {
                return Err(Error::other(
                    "目标修改不再是最近一条可撤销记录，未改动工作室",
                ));
            }
            Self::guard_comic_undo(tx, &state.board, id, &inverse)?;
            change = inverse;
            undo_of = Some(id);
        }
        let old = state.text.clone();
        let board = &mut state.board;
        let text = &mut state.text;
        let inverse = match &change {
            Change::Board(next) => {
                if board == next {
                    return Ok(state);
                }
                Some(Change::Board(std::mem::replace(board, next.clone())))
            }
            Change::Edit(cmd) => match cmd {
                Command::Prompt { positive, negative } => {
                    if [positive, negative].iter().any(|v| {
                        v.len() > 16384
                            || v.chars()
                                .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
                    }) {
                        return Err(Error::other("提示词过长或包含无效字符"));
                    }
                    text.positive = positive.clone();
                    text.negative = negative.clone();
                    Some(Change::Edit(Command::Prompt {
                        positive: old.positive.clone(),
                        negative: old.negative.clone(),
                    }))
                }
                Command::Dialogue { panel, text: value } => {
                    let i = index(*panel)?;
                    let previous = old.dialogues.inspect(i).map_err(Error::other)?;
                    if value.len() > 16384 {
                        return Err(Error::other("对白过长"));
                    }
                    text.dialogues
                        .edit_from_gui(i, value.clone())
                        .map_err(Error::other)?;
                    Some(Change::Edit(Command::Dialogue {
                        panel: *panel,
                        text: previous.text.clone(),
                    }))
                }
                Command::Select { selected } => {
                    text.selected = *selected;
                    if selected.is_some() && state.selected().is_none() {
                        return Err(invalid());
                    }
                    None
                }
                Command::Note {
                    scene,
                    panel,
                    text: value,
                } => {
                    let (s, p) = (index(*scene)?, index(*panel)?);
                    let previous = board
                        .scenes()
                        .get(s)
                        .and_then(|s| s.panels.get(p))
                        .ok_or_else(invalid)?
                        .clone();
                    if &previous == value {
                        return Ok(state);
                    }
                    board.set_note(s, p, value.clone())?;
                    Some(Change::Edit(Command::Note {
                        scene: *scene,
                        panel: *panel,
                        text: previous,
                    }))
                }
                Command::AddScene | Command::AddPanel { .. } => {
                    let before = board.clone();
                    if let Command::AddPanel { scene } = cmd {
                        board.add_panel(index(*scene)?)?;
                    } else {
                        board.add_scene()?;
                    }
                    Some(Change::Board(before))
                }
                Command::Undo | Command::UndoRevision { .. } => {
                    return Err(Error::other("无效撤销记录"));
                }
            },
        };
        if matches!(
            change,
            Change::Board(_)
                | Change::Edit(Command::Note { .. } | Command::AddScene | Command::AddPanel { .. })
        ) {
            state.board.write(tx)?;
            if state.selected().is_none() {
                state.text.selected = None;
            }
        } else if state.text == old {
            return Ok(state);
        }
        if state.text != old {
            tx.execute(
                "INSERT OR REPLACE INTO studio VALUES(1,?)",
                [serde_json::to_string(&state.text)?],
            )
            .map_err(Error::other)?;
        }
        if let Some(id) = undo_of {
            tx.execute("UPDATE events SET inverse=NULL WHERE version=?", [id])
                .map_err(Error::other)?;
        }
        state.version = state
            .version
            .checked_add(1)
            .ok_or_else(|| Error::other("工作室版本已达上限"))?;
        let event = Event {
            version: state.version,
            origin,
            change,
            undo_of,
        };
        let inverse = if undo_of.is_none() {
            inverse.map(|v| serde_json::to_string(&v)).transpose()?
        } else {
            None
        };
        tx.execute(
            "INSERT INTO events VALUES(?,?,?)",
            params![state.version, serde_json::to_string(&event)?, inverse],
        )
        .map_err(Error::other)?;
        Ok(state)
    }
}
