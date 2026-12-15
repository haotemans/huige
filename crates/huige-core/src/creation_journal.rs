//! Local creation-session history. Never sent to a model.
use rusqlite::{Connection, params};
use std::{fs, io, path::Path};
const LIMIT: usize = 32;
pub fn load(path: &Path) -> io::Result<Vec<String>> {
    if !path.try_exists()? {
        return Ok(Vec::new());
    }
    let db =
        Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(io::Error::other)?;
    if !db.table_exists(None, "journal").map_err(io::Error::other)? {
        return Ok(Vec::new());
    }
    let mut q = db.prepare("SELECT entry FROM journal ORDER BY id ASC LIMIT ?1").map_err(io::Error::other)?;
    let rows = q.query_map([LIMIT as i64], |r| r.get(0)).map_err(io::Error::other)?;
    rows.collect::<Result<Vec<_>, _>>().map_err(io::Error::other)
}
pub fn append(path: &Path, entry: &str) -> io::Result<()> {
    let root = path.parent().ok_or_else(|| io::Error::other("找不到本地任务记录目录"))?;
    fs::create_dir_all(root)?;
    let mut db = Connection::open(path).map_err(io::Error::other)?;
    let tx = db.transaction().map_err(io::Error::other)?;
    tx.execute_batch("CREATE TABLE IF NOT EXISTS journal(id INTEGER PRIMARY KEY,entry TEXT NOT NULL)")
        .map_err(io::Error::other)?;
    tx.execute("INSERT INTO journal(entry) VALUES(?1)", params![entry.chars().take(300).collect::<String>()])
        .map_err(io::Error::other)?;
    tx.execute(
        "DELETE FROM journal WHERE id NOT IN (SELECT id FROM journal ORDER BY id DESC LIMIT ?1)",
        [LIMIT as i64],
    )
    .map_err(io::Error::other)?;
    tx.commit().map_err(io::Error::other)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reload_keeps_latest_records_in_order() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("journal.sqlite");
        assert!(load(&p).unwrap().is_empty());
        for n in 0..40 {
            append(&p, &format!("任务 {n}")).unwrap();
        }
        let rows = load(&p).unwrap();
        assert_eq!(rows.len(), 32);
        assert_eq!(rows[0], "任务 8");
        assert_eq!(rows.last().unwrap(), "任务 39");
    }
}

/// Read-only transcripts are separate from the volatile context sent to a provider.
#[derive(Default, Clone, serde::Serialize, serde::Deserialize)]
pub struct Transcript {
    pub lines: Vec<String>,
}

pub fn save_chat(path: &Path, id: Option<i64>, transcript: &Transcript) -> io::Result<i64> {
    fs::create_dir_all(path.parent().ok_or_else(|| io::Error::other("缺少会话目录"))?)?;
    let mut db = Connection::open(path).map_err(io::Error::other)?;
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(io::Error::other)?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS chats(id INTEGER PRIMARY KEY AUTOINCREMENT, transcript TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS journal(id INTEGER PRIMARY KEY,entry TEXT NOT NULL);",
    )
    .map_err(io::Error::other)?;
    let encoded = serde_json::to_string(transcript)?;
    let updated = tx
        .execute("UPDATE chats SET transcript=?1 WHERE id=?2", params![encoded, id])
        .map_err(io::Error::other)?;
    let id = if updated == 0 {
        tx.execute("INSERT INTO chats(transcript) VALUES(?1)", [encoded]).map_err(io::Error::other)?;
        tx.last_insert_rowid()
    } else {
        id.unwrap()
    };
    tx.execute("DELETE FROM chats WHERE id NOT IN (SELECT id FROM chats ORDER BY id DESC LIMIT 20)", [])
        .map_err(io::Error::other)?;
    tx.commit().map_err(io::Error::other)?;
    Ok(id)
}

pub fn chats(path: &Path) -> io::Result<Vec<Transcript>> {
    if !path.try_exists()? {
        return Ok(Vec::new());
    }
    let db =
        Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(io::Error::other)?;
    if !db.table_exists(None, "chats").map_err(io::Error::other)? {
        return Ok(Vec::new());
    }
    let mut query =
        db.prepare("SELECT transcript FROM chats ORDER BY id DESC LIMIT 20").map_err(io::Error::other)?;
    let rows = query.query_map([], |row| row.get::<_, String>(0)).map_err(io::Error::other)?;
    rows.map(|row| Ok(serde_json::from_str(&row.map_err(io::Error::other)?)?)).collect()
}

#[test]
fn chat_history_keeps_separate_sessions_and_legacy_entries() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("journal.sqlite");
    append(&path, "旧记录").unwrap();
    assert!(chats(&path).unwrap().is_empty());
    let mut first = Transcript { lines: vec!["你好".into()] };
    let id = save_chat(&path, None, &first).unwrap();
    first.lines.push("回复".repeat(500));
    save_chat(&path, Some(id), &first).unwrap();
    save_chat(&path, None, &Transcript { lines: vec!["下一次".into()] }).unwrap();
    let history = chats(&path).unwrap();
    assert_eq!(history.len(), 2);
    assert_eq!(history[1].lines, first.lines);
    assert_eq!(load(&path).unwrap(), ["旧记录"]);
}

/// One recoverable proposal per local studio. IDs are never reused.
pub struct PendingRecord {
    pub id: i64,
    pub payload: String,
}

const MAX_PENDING_BYTES: usize = 8 * 1024 * 1024;

pub fn load_pending(path: &Path) -> io::Result<Option<PendingRecord>> {
    use rusqlite::OptionalExtension;
    if !path.try_exists()? {
        return Ok(None);
    }
    let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(io::Error::other)?;
    if !db.table_exists(None, "pending_proposal").map_err(io::Error::other)? {
        return Ok(None);
    }
    db.query_row(
        "SELECT id, CASE WHEN length(CAST(payload AS BLOB)) <= ?1 THEN payload END
         FROM pending_proposal WHERE slot=1",
        [MAX_PENDING_BYTES as i64],
        |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Option<String>>(1)?)),
    )
    .optional()
    .map_err(io::Error::other)?
    .map(|(id, data)| data.map(|payload| PendingRecord { id, payload })
        .ok_or_else(|| io::Error::other("待确认提案过大，未读取")))
    .transpose()
}

/// Compare-and-swap. Pass `None` as payload to consume or discard the exact record.
pub fn replace_pending(path: &Path, expected: Option<i64>, payload: Option<&str>) -> io::Result<Option<i64>> {
    use rusqlite::OptionalExtension;
    if payload.is_some_and(|value| value.is_empty() || value.len() > MAX_PENDING_BYTES) {
        return Err(io::Error::other("待确认提案为空或过大"));
    }
    fs::create_dir_all(path.parent().ok_or_else(|| io::Error::other("缺少会话目录"))?)?;
    let mut db = Connection::open(path).map_err(io::Error::other)?;
    db.busy_timeout(std::time::Duration::from_millis(250)).map_err(io::Error::other)?;
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(io::Error::other)?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS pending_proposal(
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            slot INTEGER UNIQUE NOT NULL CHECK(slot=1),
            payload TEXT NOT NULL
        );",
    ).map_err(io::Error::other)?;
    let current = tx.query_row("SELECT id FROM pending_proposal WHERE slot=1", [], |r| r.get::<_, i64>(0))
        .optional().map_err(io::Error::other)?;
    if current != expected {
        return Err(io::Error::other("待确认提案已在其他窗口更改，请重开绘格后查看"));
    }
    tx.execute("DELETE FROM pending_proposal WHERE slot=1", []).map_err(io::Error::other)?;
    let id = if let Some(payload) = payload {
        tx.execute("INSERT INTO pending_proposal(slot,payload) VALUES(1,?1)", [payload]).map_err(io::Error::other)?;
        Some(tx.last_insert_rowid())
    } else {
        None
    };
    tx.commit().map_err(io::Error::other)?;
    Ok(id)
}

#[test]
fn pending_record_is_single_use_and_not_part_of_chat_history() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("journal.sqlite");
    save_chat(&path, None, &Transcript { lines: vec!["历史仍保留".into()] })?;
    assert!(load_pending(&path)?.is_none());
    let first = replace_pending(&path, None, Some("first"))?;
    assert_eq!(load_pending(&path)?.unwrap().payload, "first");
    assert!(replace_pending(&path, None, Some("other window")).is_err());
    let second = replace_pending(&path, first, Some("second"))?;
    assert_ne!(second, first);
    assert!(replace_pending(&path, first, None).is_err());
    assert_eq!(load_pending(&path)?.unwrap().id, second.unwrap());
    replace_pending(&path, second, None)?;
    assert!(load_pending(&path)?.is_none());
    assert!(replace_pending(&path, second, None).is_err());
    assert_eq!(chats(&path)?[0].lines, ["历史仍保留"]);
    Ok(())
}
