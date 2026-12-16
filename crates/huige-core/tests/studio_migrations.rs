//! Legacy board and sync SQL fixtures use the old GPUI/CLI wire format.
use huige_core::sync::{Command, Origin, Store};
use rusqlite::Connection;
use std::{error::Error, fs, path::Path, sync::Barrier, thread};

type Result = std::result::Result<(), Box<dyn Error>>;
const LEGACY_BOARD: &str = r#"CREATE TABLE storyboard (id INTEGER PRIMARY KEY, payload TEXT NOT NULL);
    INSERT INTO storyboard VALUES (1, '{"scenes":[{"panels":["旧分镜"]}]}');"#;
const LEGACY_SYNC: &str = r#"CREATE TABLE studio(id INTEGER PRIMARY KEY,payload TEXT NOT NULL);
    CREATE TABLE events(version INTEGER PRIMARY KEY,event TEXT NOT NULL,inverse TEXT);
    INSERT INTO studio VALUES (1, '{"positive":"雾中灯塔","negative":"blur","dialogues":{"panels":[{"text":"末班车快到了。","revision":0},{"text":"你确定是这里？","revision":0},{"text":"我记得这一站。","revision":0},{"text":"走吧，灯还亮着。","revision":0}]},"selected":{"scene":1,"panel":1}}');
    INSERT INTO events VALUES(1,'{"version":1,"origin":"cli","change":{"edit":{"op":"prompt","positive":"雾中灯塔","negative":"blur"}},"undo_of":null}','{"edit":{"op":"prompt","positive":"1girl, masterpiece, best quality","negative":""}}');
    INSERT INTO events VALUES(2,'{"version":2,"origin":"gui","change":{"edit":{"op":"select","selected":{"scene":1,"panel":1}}},"undo_of":null}',NULL);"#;

// Only in synthetic temporary test fixtures. Strip the two empty queue tables
// (including their indexes) and checkpoints, leaving the exact pre-V2 schema at the requested level.
fn pre_queue(db: &Connection, version: i64) -> rusqlite::Result<()> {
    db.execute_batch(
        "DROP TABLE generation_events; DROP TABLE generation_intents; DROP TABLE prompt_checkpoints;",
    )?;
    db.pragma_update(None, "user_version", version)
}

fn schema(path: &Path) -> rusqlite::Result<i64> {
    Connection::open(path)?.pragma_query_value(None, "user_version", |r| r.get(0))
}

#[test]
fn legacy_prompt_selection_cursor_and_undo_survive_upgrade() -> Result {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("storyboard.sqlite");
    let db = Connection::open(&path)?;
    db.execute_batch(LEGACY_BOARD)?;
    db.execute_batch(LEGACY_SYNC)?;
    let read = || -> rusqlite::Result<(String, String, String, String)> {
        db.query_row(
            "SELECT s.payload, t.payload, e.event, e.inverse FROM storyboard s,studio t,events e WHERE e.version=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
    };
    let raw = read()?;
    let store = Store::open(&path)?;
    assert_eq!(schema(&path)?, 2);
    assert_eq!(read()?, raw);
    let snapshot = store.snapshot()?;
    assert_eq!(snapshot.version, 2);
    assert_eq!(snapshot.text.positive, "雾中灯塔");
    assert_eq!(snapshot.text.negative, "blur");
    assert_eq!(snapshot.selected_story_note(), Some((1, 1, "旧分镜")));
    assert!(store.events(2)?.is_empty());
    drop(store);
    let restored =
        Store::open(&path)?.apply(2, Command::UndoRevision { version: 1 }, Origin::Agent)?;
    assert_eq!(restored.version, 3);
    assert_eq!(restored.text.positive, "1girl, masterpiece, best quality");
    assert_eq!(Store::open(&path)?.events(2)?[0].undo_of, Some(1));
    Ok(())
}

#[test]
fn pr12_pending_and_applied_receipts_keep_their_identity() -> Result {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("storyboard.sqlite");
    let db = Connection::open(&path)?;
    db.execute_batch(LEGACY_BOARD)?;
    db.execute_batch(LEGACY_SYNC)?;
    let mut store = Store::open(&path)?;
    let approved = store.stage_comic_note(2, 1, 1, "新内容".into())?;
    let receipt = store.approve_comic_note(2, approved.id)?;
    let draft = store.stage_comic_note(3, 1, 1, "待确认".into())?;
    drop(store);
    // PR #12 has the same receipt table and partial unique index, without a marker.
    pre_queue(&db, 0)?;
    let mut reopened = Store::open(&path)?;
    assert_eq!(reopened.pending_comic_note()?, Some(draft));
    assert_eq!(reopened.approve_comic_note(2, approved.id)?, receipt);
    assert!(reopened.events(3)?.is_empty());
    assert!(reopened.undo_comic_note(3, approved.id)?.undone);
    assert_eq!(
        reopened.snapshot()?.selected_story_note(),
        Some((1, 1, "旧分镜"))
    );
    Ok(())
}

#[test]
fn invalid_inputs_do_not_leave_even_partially_created_tables() -> Result {
    for (schema, data) in [
        (
            "CREATE TABLE chats(id INTEGER PRIMARY KEY,transcript TEXT)",
            "",
        ),
        (
            "CREATE TABLE storyboard(id INTEGER PRIMARY KEY,payload BLOB)",
            "",
        ),
        (LEGACY_BOARD, "PRAGMA user_version=42"),
        (LEGACY_BOARD, "PRAGMA user_version=1"),
        (LEGACY_BOARD, "UPDATE storyboard SET payload='bad'"),
        (
            LEGACY_BOARD,
            "CREATE TABLE studio(id INTEGER PRIMARY KEY,payload TEXT NOT NULL)",
        ),
        (
            LEGACY_SYNC,
            "UPDATE events SET inverse='bad' WHERE version=1",
        ),
        (LEGACY_SYNC, "DELETE FROM studio"),
        (LEGACY_SYNC, "UPDATE studio SET payload='{}'"),
        (LEGACY_SYNC, "DELETE FROM events WHERE version=1"),
        (LEGACY_SYNC, "UPDATE events SET event='{}' WHERE version=1"),
    ] {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("storyboard.sqlite");
        let db = Connection::open(&path)?;
        if schema == LEGACY_SYNC {
            db.execute_batch(LEGACY_BOARD)?;
        }
        db.execute_batch(schema)?;
        db.execute_batch(data)?;
        drop(db);
        let raw = fs::read(&path)?;
        assert!(Store::open(&path).is_err(), "unexpected adoption: {data}");
        assert_eq!(fs::read(&path)?, raw, "migration leaked changes: {data}");
    }
    Ok(())
}

#[test]
fn first_openers_serialize_and_later_readers_do_not_take_a_write_lock() -> Result {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("storyboard.sqlite");
    let db = Connection::open(&path)?;
    db.execute_batch(LEGACY_BOARD)?;
    let gate = Barrier::new(3);
    thread::scope(|scope| {
        for _ in 0..3 {
            scope.spawn(|| {
                gate.wait();
                let snapshot = Store::open(&path).unwrap().snapshot().unwrap();
                assert_eq!(snapshot.version, 0);
                assert_eq!(snapshot.board.scenes()[0].panels, ["旧分镜"]);
            });
        }
    });
    assert_eq!(schema(&path)?, 2);
    db.execute_batch("BEGIN IMMEDIATE")?;
    let raw = fs::read(&path)?;
    assert!(Store::open(&path)?.events(0)?.is_empty());
    assert_eq!(fs::read(&path)?, raw);
    db.execute_batch("ROLLBACK")?;
    Ok(())
}

#[test]
fn legacy_approval_cannot_claim_a_manual_prompt_or_lose_committed_state() -> Result {
    for marker in [0, 1] {
        for damage in [
            "UPDATE comic_note_approvals SET applied_version=3",
            "UPDATE events SET inverse=(SELECT inverse FROM events WHERE version=3) WHERE version=2",
            "UPDATE events SET event=json_set(event,'$.origin','cli') WHERE version=2",
            "UPDATE events SET event=json_set(event,'$.undo_of',1) WHERE version=2",
            "UPDATE comic_note_approvals SET applied_version=4",
            "DELETE FROM storyboard",
            "DELETE FROM studio",
        ] {
            let dir = tempfile::tempdir()?;
            let path = dir.path().join("storyboard.sqlite");
            let mut store = Store::open(&path)?;
            store.apply(0, Command::AddScene, Origin::Cli)?;
            let id = store.stage_comic_note(1, 1, 1, "旧提案".into())?.id;
            store.approve_comic_note(1, id)?;
            store.apply(
                2,
                Command::Prompt {
                    positive: "手工".into(),
                    negative: "保留".into(),
                },
                Origin::Gui,
            )?;
            let db = Connection::open(&path)?;
            db.execute_batch(damage)?;
            if damage.starts_with("UPDATE") {
                assert!(store.undo_comic_note(3, id).is_err());
                assert_eq!(store.snapshot()?.text.positive, "手工");
            }
            drop(store);
            pre_queue(&db, marker)?;
            drop(db);
            let raw = fs::read(&path)?;
            assert!(Store::open(&path).is_err(), "unexpected adoption: {damage}");
            assert_eq!(schema(&path)?, marker);
            assert!(
                fs::read(&path)? == raw,
                "migration leaked changes: {damage}"
            );
        }
    }
    Ok(())
}

#[test]
fn v1_upgrade_has_no_retroactive_requests_or_cursor_changes() -> Result {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("storyboard.sqlite");
    let db = Connection::open(&path)?;
    db.execute_batch(LEGACY_BOARD)?;
    db.execute_batch(LEGACY_SYNC)?;
    drop(Store::open(&path)?);
    pre_queue(&db, 1)?;
    let store = Store::open(&path)?;
    assert_eq!(schema(&path)?, 2);
    assert_eq!(store.snapshot()?.version, 2);
    for sql in [
        "SELECT count(*) FROM generation_intents",
        "SELECT count(*) FROM generation_events",
    ] {
        assert_eq!(db.query_row(sql, [], |r| r.get::<_, i64>(0))?, 0);
    }
    // A later failure must not "repair" missing queue state into an empty queue.
    drop(store);
    db.execute_batch("DROP TABLE generation_events")?;
    drop(db);
    let original = fs::read(&path)?;
    assert!(Store::open(&path).is_err());
    assert!(fs::read(&path)? == original);
    Ok(())
}
