//! Exact, read-only before/after pairs from the studio's committed prompt events.
use super::{
    Change, Command, Event, Origin, Store,
    prompt::{decimal, optional_decimal},
};
use rusqlite::{Connection, OptionalExtension};
use serde::Serialize;
use std::io::{Error, ErrorKind, Result};

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct RevisionText {
    pub positive: String,
    pub negative: String,
}

impl RevisionText {
    fn from_change(change: Change) -> Option<Self> {
        match change {
            Change::Edit(Command::Prompt { positive, negative }) => {
                Some(Self { positive, negative })
            }
            _ => None,
        }
    }
}

/// The version identifies the event, not a write token or an available undo target.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptRevision {
    #[serde(serialize_with = "decimal")]
    pub version: i64,
    pub origin: Origin,
    #[serde(serialize_with = "optional_decimal")]
    pub undo_of: Option<i64>,
    pub before: RevisionText,
    pub after: RevisionText,
}

fn unavailable() -> Error {
    Error::new(ErrorKind::InvalidData, "提示词历史证据缺失或不一致")
}

fn event(db: &Connection, version: i64) -> Result<Option<(Event, Option<String>)>> {
    let row: Option<(String, Option<String>)> = db
        .query_row(
            "SELECT event,inverse FROM events WHERE version=?1",
            [version],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|e| match e {
            rusqlite::Error::InvalidColumnType(..)
            | rusqlite::Error::FromSqlConversionFailure(..) => unavailable(),
            _ => Error::other(e),
        })?;
    let Some((raw, inverse)) = row else {
        return Ok(None);
    };
    let item: Event = serde_json::from_str(&raw).map_err(|_| unavailable())?;
    if item.version != version {
        return Err(unavailable());
    }
    Ok(Some((item, inverse)))
}

// Legacy undo consumes the original inverse in the same transaction that appends
// its replacement event. Pair by the explicit undo_of edge, never by proximity.
fn undo_version(db: &Connection, target: i64) -> Result<i64> {
    let mut query = db
        .prepare(
            "SELECT version FROM events WHERE version>?1
         AND CASE WHEN json_valid(event) THEN json_extract(event,'$.undo_of') END = ?1
         LIMIT 2",
        )
        .map_err(Error::other)?;
    let mut rows = query.query([target]).map_err(Error::other)?;
    let version = rows
        .next()
        .map_err(Error::other)?
        .ok_or_else(unavailable)?
        .get(0)
        .map_err(Error::other)?;
    if rows.next().map_err(Error::other)?.is_some() {
        return Err(unavailable());
    }
    Ok(version)
}

impl Store {
    /// Inspect one committed edit, without consulting current text or consuming undo.
    /// Missing versions and non-prompt changes yield None. Incomplete evidence fails
    /// closed with InvalidData; never substitute the editor, defaults or a nearby edit.
    pub fn prompt_revision(&self, version: i64) -> Result<Option<PromptRevision>> {
        if version <= 0 {
            return Ok(None);
        }
        let tx = self.0.unchecked_transaction().map_err(Error::other)?;
        let Some((record, inverse)) = event(&tx, version)? else {
            return Ok(None);
        };
        let Some(after) = RevisionText::from_change(record.change) else {
            return Ok(None);
        };
        let prior = match (record.undo_of, inverse) {
            (None, Some(raw)) => serde_json::from_str(&raw).map_err(|_| unavailable())?,
            (None, None) => {
                let undo = undo_version(&tx, version)?;
                let (item, inverse) = event(&tx, undo)?.ok_or_else(unavailable)?;
                if item.undo_of != Some(version) || inverse.is_some() {
                    return Err(unavailable());
                }
                item.change
            }
            (Some(target), None) if target > 0 && target < version => {
                let (item, inverse) = event(&tx, target)?.ok_or_else(unavailable)?;
                if item.undo_of.is_some()
                    || inverse.is_some()
                    || undo_version(&tx, target)? != version
                {
                    return Err(unavailable());
                }
                item.change
            }
            _ => return Err(unavailable()),
        };
        let before = RevisionText::from_change(prior).ok_or_else(unavailable)?;
        if before == after {
            return Err(unavailable()); // A no-op never emitted a real prompt event.
        }
        Ok(Some(PromptRevision {
            version,
            origin: record.origin,
            undo_of: record.undo_of,
            before,
            after,
        }))
    }
}
