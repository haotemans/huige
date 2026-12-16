//! Only projects/storyboard.sqlite. Tags and the private chat journal are separate files.
use super::{Change, Command, Event, Store};
use rusqlite::{Connection, TransactionBehavior};
use std::io::{Error, ErrorKind, Result};

const CURRENT: i64 = 2;

// In dependency order: original GPUI board, shared studio/event log, then PR #11 approvals.
// Keep old column order and constraints: older clients insert rows positionally.
const V1: &[(&str, &str)] = &[
    (
        "storyboard",
        "CREATE TABLE storyboard(id INTEGER PRIMARY KEY,payload TEXT NOT NULL)",
    ),
    (
        "studio",
        "CREATE TABLE studio(id INTEGER PRIMARY KEY,payload TEXT NOT NULL)",
    ),
    (
        "events",
        "CREATE TABLE events(version INTEGER PRIMARY KEY,event TEXT NOT NULL,inverse TEXT)",
    ),
    (
        "comic_note_approvals",
        "CREATE TABLE comic_note_approvals(
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        pending TEXT,
        applied_version INTEGER UNIQUE,
        CHECK(pending IS NULL OR applied_version IS NULL)
    )",
    ),
    (
        "one_pending_comic_note",
        "CREATE UNIQUE INDEX one_pending_comic_note
        ON comic_note_approvals ((1)) WHERE pending IS NOT NULL",
    ),
];

// A04 queue receipts and delivery cursor. No retroactive job creation from prompts.
// Queue events intentionally do not advance the studio editing/undo cursor.
const V2: &[(&str, &str)] = &[
    (
        "generation_intents",
        "CREATE TABLE generation_intents(
        operation_id TEXT PRIMARY KEY NOT NULL,
        project_id TEXT NOT NULL,
        session_id TEXT NOT NULL,
        payload TEXT NOT NULL,
        unit TEXT NOT NULL,
        reserved INTEGER NOT NULL CHECK(reserved>=0),
        state INTEGER NOT NULL CHECK(state BETWEEN 0 AND 4),
        charged INTEGER CHECK(charged>=0),
        output_id TEXT,
        CHECK((state=2 AND charged IS NOT NULL AND output_id IS NOT NULL)
        OR (state<>2 AND charged IS NULL AND output_id IS NULL))
    )",
    ),
    (
        "generation_events",
        "CREATE TABLE generation_events(
        seq INTEGER PRIMARY KEY,
        operation_id TEXT NOT NULL REFERENCES generation_intents(operation_id),
        state INTEGER NOT NULL CHECK(state BETWEEN 0 AND 4),
        origin INTEGER NOT NULL CHECK(origin BETWEEN 0 AND 2),
        pool TEXT NOT NULL,
        queued_payload TEXT,
        charged INTEGER CHECK(charged>=0),
        output_id TEXT,
        CHECK((state=0 AND queued_payload IS NOT NULL) OR (state<>0 AND queued_payload IS NULL)),
        CHECK((state=2 AND charged IS NOT NULL AND output_id IS NOT NULL)
        OR (state<>2 AND charged IS NULL AND output_id IS NULL))
    )",
    ),
    (
        "generation_budget",
        "CREATE INDEX generation_budget ON generation_intents(unit,state,reserved,charged)",
    ),
    (
        "generation_scope",
        "CREATE INDEX generation_scope ON generation_intents(project_id,session_id,operation_id)",
    ),
    (
        "generation_event_operation",
        "CREATE INDEX generation_event_operation ON generation_events(operation_id,seq)",
    ),
    (
        "generation_event_pool",
        "CREATE INDEX generation_event_pool ON generation_events(pool,operation_id)",
    ),
    (
        "prompt_checkpoints",
        "CREATE TABLE prompt_checkpoints(id INTEGER PRIMARY KEY AUTOINCREMENT,owner TEXT NOT NULL UNIQUE,payload TEXT NOT NULL)",
    ),
];
const OBJECTS: usize = V1.len() + V2.len();

fn invalid(message: &'static str) -> Error {
    Error::new(ErrorKind::InvalidData, message)
}

fn version(db: &Connection) -> Result<i64> {
    let value = db
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .map_err(Error::other)?;
    match value {
        0..=CURRENT => Ok(value),
        _ => Err(invalid("不支持此工作室数据库版本，请使用对应版本的绘格")),
    }
}

// SQLite stores CREATE statements without IF NOT EXISTS. The shipped definitions contain
// no strings or quoted identifiers; ignore spacing around punctuation but not between words.
fn signature(sql: &str) -> String {
    let mut result = String::new();
    let mut space = false;
    for c in sql.chars() {
        if c.is_ascii_whitespace() {
            space = true;
            continue;
        }
        if space
            && c.is_ascii_alphanumeric()
            && result.ends_with(|c: char| c.is_ascii_alphanumeric())
        {
            result.push(' ');
        }
        result.push(c.to_ascii_lowercase());
        space = false;
    }
    result
}

// Never silently recreate an event log that should already exist, or adopt a different
// SQLite file. Allow extra application tables alongside a known Huige layout.
fn existing(db: &Connection) -> Result<usize> {
    let mut stmt = db
        .prepare("SELECT name,sql FROM sqlite_schema WHERE name NOT GLOB 'sqlite_*'")
        .map_err(Error::other)?;
    let mut rows = stmt.query([]).map_err(Error::other)?;
    let mut present = [false; OBJECTS];
    let mut empty = true;
    while let Some(row) = rows.next().map_err(Error::other)? {
        empty = false;
        let name: String = row.get(0).map_err(Error::other)?;
        if let Some((idx, (_, expected))) = V1
            .iter()
            .chain(V2)
            .enumerate()
            .find(|(_, (key, _))| *key == name)
        {
            let sql: String = row.get(1).map_err(Error::other)?;
            if signature(&sql) != signature(expected) {
                return Err(invalid("工作室数据库表或索引不兼容"));
            }
            present[idx] = true;
        }
    }
    let count = present.iter().take_while(|&&yes| yes).count();
    // 1: storyboard only; 3: synchronized; 4: approvals without the final index;
    // 5: complete. Two tables would mean the event history is missing.
    if !empty && (!matches!(count, 1 | 3..=5 | OBJECTS) || present[count..].contains(&true)) {
        return Err(invalid("文件不是已知绘格工作室数据库或结构不完整"));
    }
    Ok(count)
}

// Validate once during adoption, streaming the existing journal rather than keeping a
// second copy or rewriting any user's serialized snapshots.
fn validate_legacy(db: &Connection) -> Result<()> {
    let state = Store::read(db)?;
    Store::read_pending_comic_note(db)?;
    let (broken, has_text, has_board): (bool, bool, bool) = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM storyboard WHERE id<>1)
             OR EXISTS(SELECT 1 FROM studio WHERE id<>1)
             OR EXISTS(SELECT 1 FROM comic_note_approvals a LEFT JOIN events e
                    ON a.applied_version=e.version WHERE a.pending IS NULL AND e.version IS NULL),
             EXISTS(SELECT 1 FROM studio), EXISTS(SELECT 1 FROM storyboard)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .map_err(Error::other)?;
    if broken || (state.text.selected.is_some() && state.selected().is_none()) {
        return Err(invalid("工作室记录不完整"));
    }
    let mut stmt = db
        .prepare("SELECT e.version,e.event,e.inverse,a.id,json_extract(e.event,'$.comic_note_approval') FROM events e
                   LEFT JOIN comic_note_approvals a ON a.applied_version=e.version ORDER BY e.version")
        .map_err(Error::other)?;
    let mut rows = stmt.query([]).map_err(Error::other)?;
    let mut previous = 0;
    let mut previous_receipt = 0;
    while let Some(row) = rows.next().map_err(Error::other)? {
        let id: i64 = row.get(0).map_err(Error::other)?;
        let raw: String = row.get(1).map_err(Error::other)?;
        let event: Event = serde_json::from_str(&raw)?;
        if id != previous + 1 || event.version != id {
            return Err(invalid("工作室事件版本不连续或不匹配"));
        }
        // A missing singleton is valid before the first edit of that kind. After
        // that, accepting the default would silently discard committed user state.
        let has_snapshot = match event.change {
            Change::Board(_)
            | Change::Edit(Command::AddScene | Command::AddPanel { .. } | Command::Note { .. }) => {
                has_board
            }
            Change::Edit(
                Command::Prompt { .. } | Command::Dialogue { .. } | Command::Select { .. },
            ) => has_text,
            Change::Edit(Command::Undo | Command::UndoRevision { .. }) => false,
        };
        if !has_snapshot {
            return Err(invalid("工作室事件缺少对应快照"));
        }
        let inverse: Option<String> = row.get(2).map_err(Error::other)?;
        let inverse = inverse
            .as_deref()
            .map(serde_json::from_str::<Change>)
            .transpose()?;
        let receipt: Option<i64> = row.get(3).map_err(Error::other)?;
        let witness: Option<String> = row.get(4).map_err(Error::other)?;
        super::comic_approval::validate_link(
            receipt,
            id,
            &event,
            inverse.as_ref(),
            witness.as_deref(),
        )?;
        if let Some(approval_id) = receipt {
            if approval_id <= previous_receipt {
                return Err(invalid("工作室分镜回执顺序不一致"));
            }
            previous_receipt = approval_id;
            if witness.is_none()
                && let Some(Change::Edit(Command::Note { scene, panel, text })) = &inverse
                && let Some(proven) = super::comic_approval::legacy_before(db, id, *scene, *panel)?
                && &proven != text
            {
                return Err(invalid("旧分镜回执的撤销记录与历史不一致"));
            }
        }
        previous = id;
    }
    Ok(())
}

fn check_current(count: usize) -> Result<()> {
    if count == OBJECTS {
        Ok(())
    } else {
        Err(invalid("工作室数据库结构不完整，未自动重建"))
    }
}

/// A restricted observer must not run migrations or mistake an empty file for a studio.
pub(super) fn require_current(db: &Connection) -> Result<()> {
    if version(db)? != CURRENT {
        return Err(invalid("工作室需要升级，请先用绘格打开"));
    }
    check_current(existing(db)?)
}

pub(super) fn ensure(db: &mut Connection) -> Result<()> {
    db.pragma_update(None, "foreign_keys", true)
        .map_err(Error::other)?;
    if version(db)? == CURRENT {
        // A snapshot reader must not need a writer lock, or scan the full event history.
        return check_current(existing(db)?);
    }
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(Error::other)?;
    // A simultaneous GUI/CLI opener may have upgraded it while we waited.
    let from = version(&tx)?;
    let count = existing(&tx)?;
    if from == CURRENT {
        return check_current(count);
    }
    if count > V1.len() || (from == 1 && count != V1.len()) {
        return Err(invalid("工作室数据库结构与版本不符"));
    }
    // A fresh/legacy store traverses both migrations in one transaction; a previously
    // stamped v1 is revalidated before we add queue tables and publish version 2.
    for (_, sql) in &V1[count..] {
        tx.execute_batch(sql).map_err(Error::other)?;
    }
    validate_legacy(&tx)?;
    for (_, sql) in V2 {
        tx.execute_batch(sql).map_err(Error::other)?;
    }
    tx.pragma_update(None, "user_version", CURRENT)
        .map_err(Error::other)?;
    tx.commit().map_err(Error::other)
}
