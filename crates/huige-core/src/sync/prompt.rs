//! Narrow, provider-free view of the same studio used by GPUI and the headless CLI.
//! Origin is supplied by the host after authorization, never by the patch payload.
use super::{Change, Command, Origin, Store, TextState, conflict};
use rusqlite::{Connection, Transaction, TransactionBehavior};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use std::io::{Error, ErrorKind, Result};

// TS/JS numbers cannot exactly represent all SQLite INTEGER versions.
pub(super) fn decimal<S: Serializer>(n: &i64, s: S) -> std::result::Result<S::Ok, S::Error> {
    s.collect_str(n)
}

pub(super) fn optional_decimal<S: Serializer>(
    n: &Option<i64>,
    s: S,
) -> std::result::Result<S::Ok, S::Error> {
    n.map(|value| value.to_string()).serialize(s)
}

fn version<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<i64, D::Error> {
    let text = String::deserialize(d)?;
    text.parse::<i64>()
        .ok()
        .filter(|v| *v >= 0 && v.to_string() == text)
        .ok_or_else(|| de::Error::custom("版本必须是非负十进制整数字符串"))
}

fn field<'de, D: Deserializer<'de>>(d: D) -> std::result::Result<Option<String>, D::Error> {
    String::deserialize(d).map(Some)
}

/// Missing fields are preserved; an empty string clears one field. Null is invalid.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PromptPatch {
    #[serde(serialize_with = "decimal", deserialize_with = "version")]
    pub expected_version: i64,
    #[serde(
        default,
        deserialize_with = "field",
        skip_serializing_if = "Option::is_none"
    )]
    pub positive: Option<String>,
    #[serde(
        default,
        deserialize_with = "field",
        skip_serializing_if = "Option::is_none"
    )]
    pub negative: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptSnapshot {
    #[serde(serialize_with = "decimal")]
    pub version: i64,
    pub positive: String,
    pub negative: String,
    /// The global undo stack must not be skipped to undo an earlier prompt.
    #[serde(serialize_with = "optional_decimal")]
    pub undo_version: Option<i64>,
}

impl PromptSnapshot {
    /// A successful write that leaves the version unchanged produced no event.
    pub fn changed_since(&self, expected_version: i64) -> bool {
        self.version != expected_version
    }

    fn project(db: &Connection, version: i64, text: TextState) -> Result<Self> {
        let undo_version = match Store::undo_entry(db, &text)? {
            Some((version, Change::Edit(Command::Prompt { .. }))) => Some(version),
            _ => None,
        };
        Ok(Self {
            version,
            positive: text.positive,
            negative: text.negative,
            undo_version,
        })
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptEvent {
    #[serde(serialize_with = "decimal")]
    pub version: i64,
    pub origin: Origin,
    pub positive: String,
    pub negative: String,
    #[serde(serialize_with = "optional_decimal")]
    pub undo_of: Option<i64>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptChanges {
    /// Current head, not the pagination cursor. Do not replay an older page over it.
    pub snapshot: PromptSnapshot,
    pub events: Vec<PromptEvent>,
    /// Advances through unrelated events too, including pages with no prompt edits.
    #[serde(serialize_with = "decimal")]
    pub next_version: i64,
    pub has_more: bool,
    /// The cursor is ahead of this database or encounters a missing revision.
    /// Discard cached history, not unsaved input. Start again at next_version.
    pub reset: bool,
}

impl Store {
    /// Host-only prompt projection for a local observer. Do not use Store::local():
    /// it can create directories, initialize a studio or upgrade a legacy database.
    pub fn local_prompt_snapshot() -> Result<PromptSnapshot> {
        let root =
            super::LocalStore::default_root().ok_or_else(|| Error::other("找不到本地数据目录"))?;
        let db = Connection::open_with_flags(
            root.join("projects/storyboard.sqlite"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .map_err(|_| Error::other("没有可读的工作室，请先打开绘格并保存提示词"))?;
        db.busy_timeout(std::time::Duration::from_millis(250))
            .map_err(Error::other)?;
        let tx = db.unchecked_transaction().map_err(Error::other)?;
        super::migrations::require_current(&tx)?;
        // A regular GUI may show the initial default, but never claim it was saved.
        let saved: bool = tx
            .query_row("SELECT EXISTS(SELECT 1 FROM studio WHERE id=1)", [], |r| {
                r.get(0)
            })
            .map_err(Error::other)?;
        if !saved {
            return Err(Error::new(ErrorKind::NotFound, "工作室尚未保存编辑状态"));
        }
        PromptSnapshot::project(&tx, Self::version(&tx)?, Self::read_text(&tx)?)
            .map_err(|_| Error::new(ErrorKind::InvalidData, "工作室编辑状态不可用"))
    }

    pub fn prompt_snapshot(&self) -> Result<PromptSnapshot> {
        let tx = self.0.unchecked_transaction().map_err(Error::other)?;
        PromptSnapshot::project(&tx, Self::version(&tx)?, Self::read_text(&tx)?)
    }

    fn prompt_writer(&mut self, expected_version: i64) -> Result<Transaction<'_>> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(Error::other)?;
        if Self::version(&tx)? != expected_version {
            return Err(Error::new(ErrorKind::WouldBlock, conflict()));
        }
        Ok(tx)
    }

    /// Host-only mutation. Read omitted fields under the same write lock as the CAS.
    /// Never resubmit a stale patch against a newer version without reconciliation.
    pub fn patch_prompt(&mut self, patch: PromptPatch, origin: Origin) -> Result<PromptSnapshot> {
        if patch.positive.is_none() && patch.negative.is_none() {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "没有指定要修改的提示词",
            ));
        }
        let tx = self.prompt_writer(patch.expected_version)?;
        let text = Self::read_text(&tx)?;
        let command = Command::Prompt {
            positive: patch.positive.unwrap_or(text.positive),
            negative: patch.negative.unwrap_or(text.negative),
        };
        Self::write_prompt(tx, patch.expected_version, command, origin)
    }

    /// A UI-supplied target cannot undo a storyboard action, even if it is on top.
    pub fn undo_prompt(
        &mut self,
        expected_version: i64,
        target_version: i64,
        origin: Origin,
    ) -> Result<PromptSnapshot> {
        let tx = self.prompt_writer(expected_version)?;
        if !matches!(Self::undo_entry(&tx, &Self::read_text(&tx)?)?, Some((v, Change::Edit(Command::Prompt { .. }))) if v == target_version)
        {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "目标提示词已不是最近可撤销的修改",
            ));
        }
        Self::write_prompt(
            tx,
            expected_version,
            Command::UndoRevision {
                version: target_version,
            },
            origin,
        )
    }

    fn write_prompt(
        tx: Transaction<'_>,
        version: i64,
        command: Command,
        origin: Origin,
    ) -> Result<PromptSnapshot> {
        let state = Self::commit_inside(&tx, Some(version), None, Change::Edit(command), origin)?;
        let reply = PromptSnapshot::project(&tx, state.version, state.text)?;
        tx.commit().map_err(Error::other)?;
        Ok(reply)
    }

    /// Poll on the same Store as the desktop. One read transaction keeps the head,
    /// undo target and page consistent even when other processes are editing.
    pub fn prompt_changes(&self, after: i64) -> Result<PromptChanges> {
        if after < 0 {
            return Err(Error::new(ErrorKind::InvalidInput, "事件游标不能为负数"));
        }
        let tx = self.0.unchecked_transaction().map_err(Error::other)?;
        let head = Self::version(&tx)?;
        let snapshot = PromptSnapshot::project(&tx, head, Self::read_text(&tx)?)?;
        let mut next = after;
        let mut events = Vec::new();
        let mut reset = after > head;
        if after < head {
            Self::visit_events(&tx, after, |event| {
                if reset || next.checked_add(1) != Some(event.version) || event.version > head {
                    reset = true;
                    return;
                }
                next = event.version;
                if let Change::Edit(Command::Prompt { positive, negative }) = event.change {
                    events.push(PromptEvent {
                        version: next,
                        origin: event.origin,
                        positive,
                        negative,
                        undo_of: event.undo_of,
                    });
                }
            })?;
            reset |= next == after;
        }
        if reset {
            events.clear();
            next = head;
        }
        Ok(PromptChanges {
            snapshot,
            events,
            next_version: next,
            has_more: next < head,
            reset,
        })
    }
}
