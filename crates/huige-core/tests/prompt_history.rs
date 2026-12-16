use huige_core::sync::{Command, Origin, PromptPatch, Store};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::io::{ErrorKind, Result};

fn edit(version: i64, text: &str) -> PromptPatch {
    PromptPatch {
        expected_version: version,
        positive: Some(text.into()),
        negative: None,
    }
}

fn revision(store: &Store, version: i64) -> Result<Value> {
    Ok(serde_json::to_value(
        store.prompt_revision(version)?.unwrap(),
    )?)
}

#[test]
fn read_diffs_survive_undo_restart_and_later_manual_work() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("studio.sqlite");
    let mut gui = Store::open(&path)?;
    let mut agent = Store::open(&path)?;
    let original = gui.prompt_snapshot()?;
    gui.patch_prompt(
        PromptPatch {
            negative: Some("过曝".into()),
            ..edit(0, "雨天")
        },
        Origin::Gui,
    )?;
    agent.patch_prompt(edit(1, "雨天\n撑伞"), Origin::Agent)?;
    let first = revision(&gui, 1)?;
    let second = revision(&gui, 2)?;
    assert_eq!(
        first["before"],
        json!({"positive": original.positive, "negative": original.negative})
    );
    assert_eq!(first["after"], second["before"]);
    assert_eq!(
        second,
        json!({
            "version": "2", "origin": "agent", "undoOf": null,
            "before": {"positive":"雨天","negative":"过曝"},
            "after": {"positive":"雨天\n撑伞","negative":"过曝"}
        })
    );
    assert_eq!(gui.prompt_snapshot()?.undo_version, Some(2));
    let log = serde_json::to_value(gui.events(0)?)?;
    // Unrelated context changes advance the cursor but are not prompt revisions.
    gui.apply(
        2,
        Command::Select {
            selected: Some(huige_core::sync::Selection {
                scene: None,
                panel: 1,
            }),
        },
        Origin::Gui,
    )?;
    assert!(agent.undo_prompt(2, 2, Origin::Agent).is_err());
    gui.undo_prompt(3, 2, Origin::Gui)?;
    agent.undo_prompt(4, 1, Origin::Cli)?;
    assert_eq!(gui.prompt_snapshot()?.positive, original.positive);
    let manual = gui.patch_prompt(edit(5, "人工接管"), Origin::Gui)?;
    assert!(agent.undo_prompt(6, 2, Origin::Agent).is_err());
    drop(agent);
    drop(gui);
    let resumed = Store::open(&path)?;
    assert_eq!(revision(&resumed, 1)?, first);
    assert_eq!(revision(&resumed, 2)?, second);
    assert_eq!(
        revision(&resumed, 4)?,
        json!({
            "version":"4", "origin":"gui", "undoOf":"2",
            "before":second["after"], "after":second["before"]
        })
    );
    assert_eq!(revision(&resumed, 5)?["after"], first["before"]);
    assert_eq!(resumed.prompt_snapshot()?, manual);
    let events = resumed.events(0)?;
    assert_eq!(events.len(), 6);
    assert_eq!(serde_json::to_value(&events[..2])?, log);
    assert_eq!(resumed.snapshot()?.text.selected.unwrap().panel, 1);
    for version in [-1, 0, 3, 7] {
        assert!(resumed.prompt_revision(version)?.is_none());
    }
    Ok(())
}

#[test]
fn unrelated_or_missing_evidence_never_falls_back_to_current_text() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("studio.sqlite");
    let mut store = Store::open(&path)?;
    store.apply(0, Command::AddScene, Origin::Gui)?;
    store.patch_prompt(edit(1, "旧文本"), Origin::Cli)?;
    let head = store.patch_prompt(edit(2, "绝不回填"), Origin::Gui)?;
    assert!(store.prompt_revision(1)?.is_none());
    let db = Connection::open(&path).unwrap();
    for corruption in [
        "UPDATE events SET inverse=NULL WHERE version=2",
        "UPDATE events SET inverse=(SELECT inverse FROM events WHERE version=1) WHERE version=2",
        "UPDATE events SET inverse='{' WHERE version=2",
        "UPDATE events SET event=(SELECT event FROM events WHERE version=3) WHERE version=2",
        "UPDATE events SET event='not-json' WHERE version=2",
        "UPDATE events SET event=x'FF' WHERE version=2",
    ] {
        db.execute(corruption, []).unwrap();
        let failure = store.prompt_revision(2).unwrap_err();
        assert_eq!(failure.kind(), ErrorKind::InvalidData, "{corruption}");
        assert!(!failure.to_string().contains("绝不回填"));
        assert_eq!(store.prompt_snapshot()?, head);
        assert_eq!(revision(&store, 3)?["before"]["positive"], "旧文本");
    }
    Ok(())
}

#[test]
fn duplicate_or_inconsistent_undo_links_are_not_trusted() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("studio.sqlite");
    let mut store = Store::open(&path)?;
    store.patch_prompt(edit(0, "测试"), Origin::Gui)?;
    store.undo_prompt(1, 1, Origin::Gui)?;
    let db = Connection::open(&path).unwrap();
    db.execute("INSERT INTO events SELECT 3,json_set(event,'$.version',3),NULL FROM events WHERE version=2", []).unwrap();
    for version in [1, 2, 3] {
        assert_eq!(
            store.prompt_revision(version).unwrap_err().kind(),
            ErrorKind::InvalidData
        );
    }
    db.execute(
        "UPDATE events SET event=json_set(event, '$.undo_of', 3) WHERE version=3",
        [],
    )
    .unwrap();
    assert_eq!(
        store.prompt_revision(3).unwrap_err().kind(),
        ErrorKind::InvalidData
    );
    assert_eq!(
        revision(&store, 1)?["after"],
        revision(&store, 2)?["before"]
    );
    Ok(())
}

#[test]
fn event_versions_are_lossless_on_the_js_boundary() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("studio.sqlite");
    let mut store = Store::open(&path)?;
    store.patch_prompt(edit(0, "早期稿"), Origin::Gui)?;
    let high = 9_007_199_254_740_993_i64;
    Connection::open(&path)
        .unwrap()
        .execute(
            "UPDATE events SET version=?1,event=json_set(event,'$.version',?1) WHERE version=1",
            [high],
        )
        .unwrap();
    store.undo_prompt(high, high, Origin::Gui)?;
    assert_eq!(revision(&store, high)?["version"], high.to_string());
    assert_eq!(revision(&store, high + 1)?["undoOf"], high.to_string());
    Ok(())
}

#[test]
fn first_legacy_edit_preserves_non_default_input_without_writing_back() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("studio.sqlite");
    let mut store = Store::open(&path)?;
    let db = Connection::open(&path).unwrap();
    let mut imported = store.snapshot()?.text;
    imported.positive = "导入的旧工程".into();
    imported.negative = "水印".into();
    db.execute(
        "INSERT OR REPLACE INTO studio(id,payload) VALUES (1,?1)",
        [serde_json::to_string(&imported)?],
    )
    .unwrap();
    store.patch_prompt(edit(0, "第一稿"), Origin::Gui)?;
    store.undo_prompt(1, 1, Origin::Gui)?;
    let data_version = || {
        db.query_row("PRAGMA data_version", [], |r| r.get::<_, i64>(0))
            .unwrap()
    };
    let before_reads = data_version();
    let original = revision(&store, 1)?;
    assert_eq!(
        original["before"],
        json!({"positive":"导入的旧工程","negative":"水印"})
    );
    assert_eq!(revision(&store, 2)?["after"], original["before"]);
    assert_eq!(revision(&store, 1)?, original);
    assert_eq!(data_version(), before_reads);
    Ok(())
}
