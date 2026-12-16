//! Local, display-only recovery of one existing chat. Not provider context, a
//! tool log, a pending approval, or permission to continue an interrupted job.
use super::MAX_CHATS;
use crate::storage::LocalStore;
use rusqlite::{Connection, OpenFlags, params, types::ValueRef};
use serde::de::{Deserialize, Deserializer, SeqAccess, Visitor};
use std::{collections::VecDeque, fmt, io};

const MAX_ITEMS: usize = 80;
// Permit even escaped control characters in 40 pairs of 4k-char questions
// and 32k-byte answers, without decoding arbitrarily large archive rows.
const MAX_JSON_BYTES: i64 = 10 * 1024 * 1024;

pub struct Thread {
    /// Existing chats.id, scoped to this store. Not an authorization token.
    pub id: i64,
    /// Older lines omitted by this read only. Prior GUI eviction is unknowable.
    pub omitted_lines: usize,
    /// No visible user message precedes these lines. Do not invent one.
    pub leading: Vec<Item>,
    pub turns: Vec<Turn>,
}

/// A display group beginning at a saved user label, not a durable execution ID.
pub struct Turn {
    pub items: Vec<Item>,
}

/// Labels reflect what the legacy UI displayed, not authenticated actors.
pub enum Item {
    User(String),
    Assistant(String),
    Activity(String),
    Unattributed(String),
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "会话记录损坏、过大或格式不兼容")
}

fn open_archive(store: &LocalStore) -> io::Result<Option<Connection>> {
    let path = store.root().join("agent/creation-session.sqlite");
    if !path.try_exists()? {
        return Ok(None);
    }
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(io::Error::other)?;
    // Pin the schema check and the read to one snapshot. Closing this read-only
    // connection ends the transaction; no changes can be committed.
    db.execute_batch("BEGIN DEFERRED").map_err(io::Error::other)?;
    if !db.table_exists(None, "chats").map_err(io::Error::other)? {
        return Ok(None); // Journal-only installation.
    }
    // A different key or added scoping columns require a new reader. Never
    // interpret a future project-scoped table as a single global archive.
    let known: bool = db
        .query_row(
            "SELECT count(*)=2 AND
             count(CASE WHEN name='id' AND upper(type)='INTEGER' AND pk=1 THEN 1 END)=1 AND
             count(CASE WHEN name='transcript' AND upper(type)='TEXT' AND pk=0 THEN 1 END)=1
             FROM pragma_table_xinfo('chats')",
            [],
            |row| row.get(0),
        )
        .map_err(io::Error::other)?;
    if !known {
        return Err(invalid());
    }
    Ok(Some(db))
}

/// Stable chat IDs, newest created first, without reading other conversations.
pub fn threads(store: &LocalStore) -> io::Result<Vec<i64>> {
    let Some(db) = open_archive(store)? else {
        return Ok(Vec::new());
    };
    let mut q =
        db.prepare("SELECT id FROM chats WHERE id>0 ORDER BY id DESC LIMIT ?1").map_err(io::Error::other)?;
    q.query_map([MAX_CHATS], |row| row.get(0))
        .map_err(io::Error::other)?
        .collect::<Result<_, _>>()
        .map_err(io::Error::other)
}

/// Reload this exact chat, never fall back to a newer one or auto-resend it.
/// Only local, trusted hosts may read the archive; it has no project ACLs.
pub fn resume_thread(store: &LocalStore, id: i64) -> io::Result<Option<Thread>> {
    if id <= 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "无效的会话编号"));
    }
    let Some(db) = open_archive(store)? else {
        return Ok(None);
    };
    let mut q = db
        .prepare(
            "SELECT CASE WHEN octet_length(transcript)<=?2 THEN transcript END
             FROM chats WHERE id=?1 AND id IN (SELECT id FROM chats ORDER BY id DESC LIMIT ?3)",
        )
        .map_err(io::Error::other)?;
    let mut rows = q.query(params![id, MAX_JSON_BYTES, MAX_CHATS]).map_err(io::Error::other)?;
    let Some(row) = rows.next().map_err(io::Error::other)? else {
        return Ok(None);
    };
    let ValueRef::Text(bytes) = row.get_ref(0).map_err(|_| invalid())? else {
        return Err(invalid());
    };
    // Serde can otherwise accept positional arrays as structs.
    if !bytes.trim_ascii_start().starts_with(b"{") {
        return Err(invalid());
    }
    let StoredChat { lines } = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    let mut thread = Thread { id, omitted_lines: lines.omitted, leading: vec![], turns: vec![] };
    for line in lines.tail {
        let item = if let Some(text) = line.strip_prefix("你 · ") {
            thread.turns.push(Turn { items: vec![] });
            Item::User(text.to_owned())
        } else if let Some(text) = line.strip_prefix("绘格 · ") {
            Item::Assistant(text.to_owned())
        } else if let Some(text) = line.strip_prefix("进度 · ") {
            Item::Activity(text.to_owned())
        } else {
            Item::Unattributed(line)
        };
        match thread.turns.last_mut() {
            Some(turn) => turn.items.push(item),
            None => thread.leading.push(item),
        }
    }
    Ok(Some(thread))
}

// Decode in one pass so even a malformed row with millions of tiny entries
// cannot force allocation of an unbounded Vec<String>. Never rewrite the row.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredChat {
    lines: Tail,
}

#[derive(Default)]
struct Tail {
    tail: VecDeque<String>,
    omitted: usize,
}

impl<'de> Deserialize<'de> for Tail {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Lines;
        impl<'de> Visitor<'de> for Lines {
            type Value = Tail;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an array of display lines")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Tail, A::Error> {
                let mut lines = Tail::default();
                while let Some(line) = seq.next_element::<String>()? {
                    if lines.tail.len() == MAX_ITEMS {
                        lines.tail.pop_front();
                        lines.omitted += 1;
                    }
                    lines.tail.push_back(line);
                }
                Ok(lines)
            }
        }
        deserializer.deserialize_seq(Lines)
    }
}
