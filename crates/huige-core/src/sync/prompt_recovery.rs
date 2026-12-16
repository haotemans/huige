//! Private editor checkpoints, not committed studio edits. Never route through
//! the generic CLI, Agent projection, event stream or an image provider.
use super::{PromptPatch, PromptSnapshot, Store};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::io::{Error, ErrorKind, Result};

// This is an upper bound on *recovery storage*, not a second prompt validator.
// Incomplete/invalid input can be salvaged; normal edits still use patch_prompt.
const MAX_BYTES: usize = 256 * 1024;

/// A trusted local window starts a new writer for each editing baseline. It
/// never takes over a pre-existing row, including another window's stale draft.
pub struct PromptCheckpointWriter {
    file: String,
    owner: String,
    base: PromptSnapshot,
    saved: Option<Saved>,
}

struct Saved {
    id: i64,
    sequence: u64,
    payload: String,
}

impl PromptCheckpointWriter {
    /// Use this exact snapshot for the editor. A new baseline needs a new writer.
    pub fn base(&self) -> &PromptSnapshot {
        &self.base
    }
}

/// Opaque exact row identity. A local row number alone is not proof of ownership.
#[derive(Clone, PartialEq, Eq)]
pub struct Checkpoint {
    file: String,
    owner: String,
    id: i64,
}

impl Checkpoint {
    pub fn id(&self) -> i64 {
        self.id
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Relation {
    SameBase,
    Diverged,
    /// Equal text does not prove who saved it. Do not auto-delete the checkpoint.
    SameText,
}

/// For local human review only. Deliberately not a command or serialized tool output.
pub struct Preview {
    pub relation: Relation,
    pub base_version: i64,
    pub positive: Option<String>,
    pub negative: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    format: u8,
    owner: String,
    base_positive: String,
    base_negative: String,
    edit: PromptPatch,
}

impl Record {
    fn valid(&self, owner: &str) -> bool {
        self.format == 1
            && self.owner == owner
            && (self.edit.positive.is_some() || self.edit.negative.is_some())
            && self.edit.positive.as_ref() != Some(&self.base_positive)
            && self.edit.negative.as_ref() != Some(&self.base_negative)
    }
}

fn changed() -> Error {
    Error::new(ErrorKind::WouldBlock, "草稿已变化，请重新核对")
}

fn damaged() -> Error {
    Error::new(ErrorKind::InvalidData, "草稿不完整或版本不兼容")
}

fn file(db: &Connection) -> Result<&str> {
    db.path()
        .filter(|path| !path.is_empty())
        .ok_or_else(|| Error::new(ErrorKind::Unsupported, "仅支持本地工作室文件"))
}

fn remove(db: &Connection, owner: &str, id: i64, expected: Option<&str>) -> Result<()> {
    let n = db
        .execute(
            "DELETE FROM prompt_checkpoints WHERE owner=?1 AND id=?2 AND (?3 IS NULL OR payload=?3)",
            params![owner, id, expected],
        )
        .map_err(Error::other)?;
    if n != 1 {
        return Err(changed());
    }
    Ok(())
}

impl Store {
    /// Capture a window's immutable baseline; nothing is saved until the first checkpoint.
    pub fn prompt_checkpoint_writer(&self) -> Result<PromptCheckpointWriter> {
        Ok(PromptCheckpointWriter {
            file: file(&self.0)?.to_owned(),
            owner: self
                .0
                .query_row("SELECT hex(randomblob(16))", [], |r| r.get(0))
                .map_err(Error::other)?,
            base: self.prompt_snapshot()?,
            saved: None,
        })
    }

    /// Pass *all* dirty fields, not just the last keystroke. Assign a strictly
    /// increasing sequence before dispatch to guard against delayed callbacks.
    /// Even when another editor advanced the head we can preserve local input;
    /// preview will then require manual reconciliation. No studio event is emitted.
    pub fn checkpoint_prompt(
        &mut self,
        writer: &mut PromptCheckpointWriter,
        sequence: u64,
        edit: PromptPatch,
    ) -> Result<Checkpoint> {
        if file(&self.0)? != writer.file
            || edit.expected_version != writer.base.version
            || sequence <= writer.saved.as_ref().map_or(0, |row| row.sequence)
        {
            return Err(changed());
        }
        let data = Record {
            format: 1,
            owner: writer.owner.clone(),
            base_positive: writer.base.positive.clone(),
            base_negative: writer.base.negative.clone(),
            edit,
        };
        let oversized = || Error::new(ErrorKind::InvalidInput, "草稿过大，保留上一个检查点");
        if data
            .edit
            .positive
            .iter()
            .chain(&data.edit.negative)
            .any(|s| s.len() > MAX_BYTES)
        {
            return Err(oversized());
        }
        if !data.valid(&writer.owner) {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "请仅提供相对基线已更改的提示词",
            ));
        }
        let payload = serde_json::to_string(&data)?;
        if payload.len() > MAX_BYTES {
            return Err(oversized());
        }
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(Error::other)?;
        if let Some(row) = &writer.saved {
            remove(&tx, &writer.owner, row.id, Some(&row.payload))?;
        }
        let id = tx
            .query_row(
                "INSERT INTO prompt_checkpoints(owner,payload) VALUES(?,?) RETURNING id",
                params![writer.owner, payload],
                |r| r.get(0),
            )
            .map_err(Error::other)?;
        tx.commit().map_err(Error::other)?;
        writer.saved = Some(Saved {
            id,
            sequence,
            payload,
        });
        Ok(Checkpoint {
            file: writer.file.clone(),
            owner: writer.owner.clone(),
            id,
        })
    }

    /// Newest first; pass the last returned id as the exclusive next cursor.
    /// Listing never loads text, including when a different row is malformed.
    pub fn prompt_checkpoints(&self, before: Option<i64>) -> Result<Vec<Checkpoint>> {
        let file = file(&self.0)?;
        let mut stmt = self
            .0
            .prepare(
                "SELECT id, CASE WHEN length(CAST(owner AS BLOB))=32 THEN owner END
             FROM prompt_checkpoints WHERE id<=?1 ORDER BY id DESC LIMIT 32",
            )
            .map_err(Error::other)?;
        let rows = stmt
            .query_map([before.map_or(i64::MAX, |n| n.saturating_sub(1))], |r| {
                Ok(Checkpoint {
                    file: file.to_owned(),
                    id: r.get(0)?,
                    owner: r.get(1)?,
                })
            })
            .map_err(Error::other)?;
        rows.map(|row| row.map_err(|_| damaged())).collect()
    }

    /// Never auto-apply, rebase or discard. Both comparisons see one database snapshot.
    pub fn preview_prompt_checkpoint(&self, key: &Checkpoint) -> Result<Preview> {
        if key.file != file(&self.0)? {
            return Err(changed());
        }
        let tx = self.0.unchecked_transaction().map_err(Error::other)?;
        let payload: Option<String> = tx
            .query_row(
                "SELECT CASE WHEN length(CAST(payload AS BLOB))<=? THEN payload END
             FROM prompt_checkpoints WHERE owner=? AND id=?",
                params![MAX_BYTES as i64, key.owner, key.id],
                |r| r.get(0),
            )
            .optional()
            .map_err(Error::other)?
            .ok_or_else(changed)?;
        let data: Record =
            serde_json::from_str(&payload.ok_or_else(damaged)?).map_err(|_| damaged())?;
        if !data.valid(&key.owner) {
            return Err(damaged());
        }
        let head = Self::read_text(&tx)?;
        let relation = if Self::version(&tx)? == data.edit.expected_version
            && head.positive == data.base_positive
            && head.negative == data.base_negative
        {
            Relation::SameBase
        } else if &head.positive == data.edit.positive.as_ref().unwrap_or(&data.base_positive)
            && &head.negative == data.edit.negative.as_ref().unwrap_or(&data.base_negative)
        {
            Relation::SameText
        } else {
            Relation::Diverged
        };
        Ok(Preview {
            relation,
            base_version: data.edit.expected_version,
            positive: data.edit.positive,
            negative: data.edit.negative,
        })
    }

    /// Explicit trusted-host action only. A delayed dismissal cannot erase a newer save.
    pub fn discard_prompt_checkpoint(&mut self, key: &Checkpoint) -> Result<()> {
        if key.file != file(&self.0)? {
            return Err(changed());
        }
        remove(&self.0, &key.owner, key.id, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_non_durable_connections() {
        let db = Store(Connection::open_in_memory().unwrap());
        assert!(
            matches!(db.prompt_checkpoint_writer(), Err(e) if e.kind() == ErrorKind::Unsupported)
        );
        assert!(
            matches!(db.prompt_checkpoints(None), Err(e) if e.kind() == ErrorKind::Unsupported)
        );
    }
}
