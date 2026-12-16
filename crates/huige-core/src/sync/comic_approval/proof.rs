//! Relationship and restore evidence, not protection against full database replacement.
use super::{Change, Command, Event, Origin, Store};
use crate::storyboard::Storyboard;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use std::io::{Error, ErrorKind, Result};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Witness {
    pub receipt_id: i64,
    pub scene: usize,
    pub panel: usize,
    pub before: String,
    pub after: String,
}

pub(super) fn bad_link() -> Error {
    Error::new(ErrorKind::InvalidData, "分镜回执与原始修改不匹配")
}

fn missing_proof() -> Error {
    Error::new(
        ErrorKind::InvalidData,
        "旧回执缺少可核验的原分镜记录；未撤销，请检查分镜后手动修改",
    )
}

fn note(change: &Change) -> Option<(usize, usize, &str)> {
    if let Change::Edit(Command::Note { scene, panel, text }) = change {
        Some((*scene, *panel, text))
    } else {
        None
    }
}

fn board_note(board: &Storyboard, scene: usize, panel: usize) -> Option<&str> {
    board
        .scenes()
        .get(scene.checked_sub(1)?)?
        .panels
        .get(panel.checked_sub(1)?)
        .map(String::as_str)
}

pub(in crate::sync) fn validate_link(
    id: Option<i64>,
    version: i64,
    event: &Event,
    inverse: Option<&Change>,
    witness: Option<&str>,
) -> Result<()> {
    if id.is_none() && witness.is_none() {
        return Ok(());
    }
    let id = id.filter(|v| *v > 0).ok_or_else(bad_link)?;
    let forward = note(&event.change).ok_or_else(bad_link)?;
    let (scene, panel, after) = forward;
    if version != event.version
        || version <= 0
        || !matches!(event.origin, Origin::Agent)
        || event.undo_of.is_some()
        || scene == 0
        || panel == 0
    {
        return Err(bad_link());
    }
    let before = inverse
        .map(|change| match note(change) {
            Some((s, p, text)) if (s, p) == (scene, panel) && text != after => Ok(text),
            _ => Err(bad_link()),
        })
        .transpose()?;
    if let Some(witness) = witness {
        let link: Witness = serde_json::from_str(witness).map_err(|_| bad_link())?;
        if link.receipt_id != id
            || (link.scene, link.panel, link.after.as_str()) != forward
            || link.before == link.after
            || before.is_some_and(|prev| prev != link.before)
        {
            return Err(bad_link());
        }
    }
    Ok(())
}

pub(super) fn store_witness(tx: &Transaction<'_>, version: i64, link: Witness) -> Result<()> {
    let data = serde_json::to_string(&link)?;
    let count = tx
        .execute(
            "UPDATE events SET event=json_set(event,'$.comic_note_approval',json(?1)) WHERE version=?2",
            params![data, version],
        )
        .map_err(Error::other)?;
    if count == 1 { Ok(()) } else { Err(bad_link()) }
}

/// Before the given version, find the last effective note or whole-board replacement.
/// AddScene/AddPanel events carry the prior Board, so those edits can reconstruct their
/// exact post-state (including a new empty panel). An old, pre-journal baseline may
/// have no independent earlier value. Unknown is never treated as empty text.
pub(in crate::sync) fn legacy_before(
    db: &Connection,
    version: i64,
    scene: usize,
    panel: usize,
) -> Result<Option<String>> {
    let row: Option<(i64, String, Option<String>)> = db
        .query_row(
            "SELECT version,event,inverse FROM events WHERE version<?1 AND (
                json_type(event,'$.change.board') IS NOT NULL
                OR json_extract(event,'$.change.edit.op') IN ('add_scene','add_panel')
                OR (json_extract(event,'$.change.edit.op')='note'
                 AND json_extract(event,'$.change.edit.scene')=?2
                 AND json_extract(event,'$.change.edit.panel')=?3)
            ) ORDER BY version DESC LIMIT 1",
            params![
                version,
                i64::try_from(scene).map_err(Error::other)?,
                i64::try_from(panel).map_err(Error::other)?
            ],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .map_err(Error::other)?;
    let Some((stored, raw, reverse)) = row else {
        return Ok(None);
    };
    let event: Event = serde_json::from_str(&raw).map_err(|_| bad_link())?;
    if event.version != stored {
        return Err(bad_link());
    }
    let before = match event.change {
        Change::Edit(Command::Note { text, .. }) => Some(text),
        Change::Board(board) => board_note(&board, scene, panel).map(str::to_owned),
        Change::Edit(operation @ (Command::AddScene | Command::AddPanel { .. })) => {
            let Some(reverse) = reverse else {
                return Ok(None);
            };
            let Change::Board(mut board) =
                serde_json::from_str(&reverse).map_err(|_| bad_link())?
            else {
                return Err(bad_link());
            };
            match operation {
                Command::AddScene => board.add_scene()?,
                Command::AddPanel { scene } => {
                    board.add_panel(scene.checked_sub(1).ok_or_else(bad_link)?)?
                }
                _ => unreachable!(),
            };
            board_note(&board, scene, panel).map(str::to_owned)
        }
        _ => return Err(bad_link()),
    };
    Ok(before)
}

pub(super) fn validate_order(db: &Connection) -> Result<()> {
    let inverted: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM (
                SELECT applied_version, lag(applied_version) OVER (ORDER BY id) AS prior_version
                FROM comic_note_approvals WHERE applied_version IS NOT NULL
            ) WHERE applied_version <= prior_version)",
            [],
            |r| r.get(0),
        )
        .map_err(Error::other)?;
    if inverted { Err(bad_link()) } else { Ok(()) }
}

/// A legacy receipt lacks an independent ID in its event. Between witnessed anchors,
/// only a one-to-one, preserved chronological series is inferable. Other Agent Note
/// writes used the very same wire shape, so an extra candidate makes the mapping ambiguous.
fn legacy_binding_unique(db: &Connection, version: i64) -> Result<bool> {
    db.query_row(
        "WITH anchors AS (
            SELECT coalesce(max(CASE WHEN e.version<?1 THEN e.version END),0) AS lo,
                   min(CASE WHEN e.version>?1 THEN e.version END) AS hi
            FROM comic_note_approvals a JOIN events e ON a.applied_version=e.version
            WHERE json_extract(e.event,'$.comic_note_approval.receipt_id')=a.id
        )
        SELECT (
            SELECT count(*) FROM events e,anchors WHERE e.version>lo AND (hi IS NULL OR e.version<hi)
               AND json_extract(e.event,'$.origin')='agent'
               AND json_extract(e.event,'$.change.edit.op')='note'
               AND json_extract(e.event,'$.undo_of') IS NULL
        ) = (
            SELECT count(*) FROM comic_note_approvals a,anchors
            WHERE a.applied_version>lo AND (hi IS NULL OR a.applied_version<hi)
        )",
        [version],
        |r| r.get(0),
    )
    .map_err(Error::other)
}

impl Store {
    // Used by both receipt-based undo and the general revision/stack undo path.
    pub(in crate::sync) fn guard_comic_undo(
        db: &Connection,
        board: &Storyboard,
        version: i64,
        inverse: &Change,
    ) -> Result<()> {
        let raw: Option<(Option<i64>, String, Option<String>)> = db
            .query_row(
                "SELECT a.id,e.event,json_extract(e.event,'$.comic_note_approval') FROM events e
                 LEFT JOIN comic_note_approvals a ON a.applied_version=e.version
                 WHERE e.version=?1 AND (a.id IS NOT NULL
                      OR json_extract(e.event,'$.comic_note_approval') IS NOT NULL)",
                [version],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(Error::other)?;
        let Some((id, raw, witness)) = raw else {
            return Ok(());
        };
        let event = serde_json::from_str::<Event>(&raw)?;
        validate_link(id, version, &event, Some(inverse), witness.as_deref())?;
        let (scene, panel, after) = note(&event.change).ok_or_else(bad_link)?;
        if board_note(board, scene, panel) != Some(after) {
            return Err(bad_link());
        }
        if witness.is_none() {
            validate_order(db)?;
            if !legacy_binding_unique(db, version)? {
                return Err(missing_proof());
            }
            let before = legacy_before(db, version, scene, panel)?.ok_or_else(missing_proof)?;
            if note(inverse).is_none_or(|(_, _, text)| text != before) {
                return Err(bad_link());
            }
        }
        Ok(())
    }
}
