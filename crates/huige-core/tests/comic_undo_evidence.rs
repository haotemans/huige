use huige_core::sync::{Command, Origin, Store};
use rusqlite::Connection;
use std::{error::Error, fs, path::Path};

type Result<T = ()> = std::result::Result<T, Box<dyn Error>>;

fn write_note(store: &mut Store, version: i64, panel: usize, text: &str) -> Result<i64> {
    Ok(store
        .apply(
            version,
            Command::Note {
                scene: 1,
                panel,
                text: text.into(),
            },
            Origin::Agent,
        )?
        .version)
}

fn approve(store: &mut Store, version: i64, panel: usize, text: &str) -> Result<(i64, i64)> {
    let id = store.stage_comic_note(version, 1, panel, text.into())?.id;
    Ok((id, store.approve_comic_note(version, id)?.applied_version))
}

// PR #12 published the same event without the optional witness.
fn clear_witness(db: &Connection) -> Result {
    db.execute_batch("UPDATE events SET event=json_remove(event,'$.comic_note_approval')")?;
    Ok(())
}

fn refuses_both_undo_paths(db: &Path, id: i64, version: i64) -> Result {
    let before = fs::read(db)?;
    let mut store = Store::open(db)?;
    assert!(store.undo_comic_note(version, id).is_err());
    assert!(store.apply(version, Command::Undo, Origin::Gui).is_err());
    assert!(
        store
            .apply(version, Command::UndoRevision { version }, Origin::Cli)
            .is_err()
    );
    assert!(store.events(version)?.is_empty());
    assert!(fs::read(db)? == before);
    Ok(())
}

#[test]
fn genuine_legacy_approvals_restore_prior_notes_in_order() -> Result {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("storyboard.sqlite");
    let mut store = Store::open(&path)?;
    store.apply(0, Command::AddScene, Origin::Gui)?;
    store.apply(1, Command::AddPanel { scene: 1 }, Origin::Gui)?;
    let discarded = store.stage_comic_note(2, 1, 1, "丢弃".into())?;
    store.discard_comic_note(discarded.id)?;
    let (first, v1) = approve(&mut store, 2, 1, "第一格")?;
    let (second, v2) = approve(&mut store, v1, 2, "第二格")?;
    drop(store);
    clear_witness(&Connection::open(&path)?)?;
    let mut store = Store::open(&path)?;
    assert!(store.undo_comic_note(v2, first).is_err());
    assert!(store.undo_comic_note(v2, second)?.undone);
    assert_eq!(store.snapshot()?.board.scenes()[0].panels, ["第一格", ""]);
    assert!(store.undo_comic_note(v2 + 1, first)?.undone);
    assert!(store.undo_comic_note(v2 + 1, first)?.undone);
    assert_eq!(store.snapshot()?.board.scenes()[0].panels, ["", ""]);
    Ok(())
}

#[test]
fn unknown_prejournal_note_stays_readable_but_is_not_blindly_restored() -> Result {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("storyboard.sqlite");
    let db = Connection::open(&path)?;
    db.execute_batch(
        r#"CREATE TABLE storyboard(id INTEGER PRIMARY KEY,payload TEXT NOT NULL);
        INSERT INTO storyboard VALUES(1,'{"scenes":[{"panels":["手稿原文"]}]}');"#,
    )?;
    let mut store = Store::open(&path)?;
    let (id, version) = approve(&mut store, 0, 1, "助手改稿")?;
    // Newly confirmed approvals witness even a pre-journal original.
    assert!(store.undo_comic_note(version, id)?.undone);
    assert_eq!(store.snapshot()?.board.scenes()[0].panels, ["手稿原文"]);
    // Equivalent imported baseline with only a genuine legacy unbound approval.
    let missing = dir.path().join("no-witness.sqlite");
    let newer = Store::open(&missing)?;
    drop(newer);
    let db = Connection::open(&missing)?;
    db.execute_batch(
        r#"INSERT INTO storyboard VALUES(1,'{"scenes":[{"panels":["手稿原文"]}]}');"#,
    )?;
    let mut store = Store::open(&missing)?;
    let (id, v) = approve(&mut store, 0, 1, "助手改稿")?;
    clear_witness(&db)?;
    drop(store);
    assert!(
        !Store::open(&missing)?
            .comic_note_receipt(id)?
            .unwrap()
            .undone
    );
    refuses_both_undo_paths(&missing, id, v)?;
    assert_eq!(
        Store::open(missing.as_path())?.snapshot()?.board.scenes()[0].panels,
        ["助手改稿"]
    );
    Ok(())
}

#[test]
fn same_domain_substitution_has_no_safe_legacy_binding() -> Result {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("storyboard.sqlite");
    let mut store = Store::open(&path)?;
    store.apply(0, Command::AddScene, Origin::Gui)?;
    let (id, v1) = approve(&mut store, 1, 1, "审批写入")?;
    let v2 = write_note(&mut store, v1, 1, "无审批的直接修改")?;
    let db = Connection::open(&path)?;
    clear_witness(&db)?;
    // Genuine approvals can't skip an unrelated live edit.
    assert!(store.undo_comic_note(v2, id).is_err());
    // The relinked target has a sane inverse and correct current state, but no unique binding.
    db.execute(
        "UPDATE comic_note_approvals SET applied_version=?1 WHERE id=?2",
        [v2, id],
    )?;
    drop(store);
    refuses_both_undo_paths(&path, id, v2)?;
    Ok(())
}

#[test]
fn fresh_witness_blocks_relinked_or_altered_inverse_and_generic_undo() -> Result {
    for corrupt in [
        "UPDATE comic_note_approvals SET applied_version=NULL WHERE id=2;
         UPDATE comic_note_approvals SET applied_version=4 WHERE id=1;
         UPDATE comic_note_approvals SET applied_version=3 WHERE id=2;",
        "UPDATE events SET inverse=json_set(inverse,'$.edit.text','伪造原文') WHERE version=4;",
        "UPDATE storyboard SET payload=json_set(payload,'$.scenes[0].panels[1]','已被另一个程序改写');",
    ] {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("storyboard.sqlite");
        let mut store = Store::open(&path)?;
        store.apply(0, Command::AddScene, Origin::Gui)?;
        store.apply(1, Command::AddPanel { scene: 1 }, Origin::Gui)?;
        approve(&mut store, 2, 1, "第一格")?;
        approve(&mut store, 3, 2, "第二格")?;
        drop(store);
        let db = Connection::open(&path)?;
        db.execute_batch(corrupt)?;
        let id = if corrupt.contains("applied_version") {
            1
        } else {
            2
        };
        refuses_both_undo_paths(&path, id, 4)?;
    }
    Ok(())
}
