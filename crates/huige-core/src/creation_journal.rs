//! Local creation-session history. Never sent to a model.
use rusqlite::{Connection, params};
use std::{fs, io, path::Path};

pub mod thread;

const LIMIT: usize = 32;
const MAX_CHATS: i64 = 20;

pub fn load(path: &Path) -> io::Result<Vec<String>> {
    if !path.try_exists()? {
        return Ok(Vec::new());
    }
    let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(io::Error::other)?;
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
    let tx =
        db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(io::Error::other)?;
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
    tx.execute(
        "DELETE FROM chats WHERE id NOT IN (SELECT id FROM chats ORDER BY id DESC LIMIT ?1)",
        [MAX_CHATS],
    )
    .map_err(io::Error::other)?;
    tx.commit().map_err(io::Error::other)?;
    Ok(id)
}

pub fn chats(path: &Path) -> io::Result<Vec<Transcript>> {
    if !path.try_exists()? {
        return Ok(Vec::new());
    }
    let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(io::Error::other)?;
    if !db.table_exists(None, "chats").map_err(io::Error::other)? {
        return Ok(Vec::new());
    }
    let mut query =
        db.prepare("SELECT transcript FROM chats ORDER BY id DESC LIMIT ?1").map_err(io::Error::other)?;
    let rows = query.query_map([MAX_CHATS], |row| row.get::<_, String>(0)).map_err(io::Error::other)?;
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
