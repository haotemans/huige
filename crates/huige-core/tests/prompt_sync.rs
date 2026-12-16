use huige_core::sync::{Command, Origin::*, PromptPatch, Selection, Store};
use rusqlite::Connection;
use serde_json::{json, to_value};
use std::{
    io::{ErrorKind, Result},
    sync::{Arc, Barrier},
};

fn patch(expected_version: i64, pos: Option<&str>, neg: Option<&str>) -> PromptPatch {
    PromptPatch {
        expected_version,
        positive: pos.map(String::from),
        negative: neg.map(String::from),
    }
}

#[test]
fn patch_wire_contract_is_lossless_and_cannot_elevate_itself() -> Result<()> {
    let input = json!({"expectedVersion":"9007199254740993", "positive":"设计稿"});
    let edit: PromptPatch = serde_json::from_value(input.clone())?;
    assert_eq!(edit, patch(9_007_199_254_740_993, Some("设计稿"), None));
    assert_eq!(to_value(edit)?, input);
    for invalid in [
        json!({"positive":"x"}),
        json!({"expectedVersion":1,"positive":"x"}),
        json!({"expectedVersion":"-1","positive":"x"}),
        json!({"expectedVersion":"00","positive":"x"}),
        json!({"expectedVersion":"9223372036854775808","positive":"x"}),
        json!({"expectedVersion":"1","positive":"x","negative":null}),
        json!({"expectedVersion":"1","positive":"x","origin":"gui"}),
        json!({"expectedVersion":"1","positive":"x","generate":true}),
        json!({"expectedVersion":"1","positive":"x","approve":true}),
    ] {
        assert!(serde_json::from_value::<PromptPatch>(invalid).is_err());
    }
    Ok(())
}

#[test]
fn partial_edits_preserve_other_input_reject_stale_and_emit_only_real_changes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("studio.sqlite");
    let mut gui = Store::open(&db)?;
    let mut agent = Store::open(&db)?;
    let saved = gui.patch_prompt(patch(0, Some("水彩"), Some("噪点")), Gui)?;
    assert!(saved.changed_since(0));
    assert_eq!(agent.prompt_snapshot()?, saved);
    let edited = agent.patch_prompt(patch(1, Some("蓝色\n水彩"), None), Agent)?;
    assert_eq!(edited.negative, "噪点");
    assert_eq!(gui.prompt_snapshot()?, edited);
    let bytes = std::fs::read(&db)?;
    let stale = gui.patch_prompt(patch(1, None, Some("")), Gui).unwrap_err();
    assert_eq!(stale.kind(), ErrorKind::WouldBlock);
    assert_eq!(std::fs::read(&db)?, bytes);
    assert_eq!(agent.prompt_snapshot()?, edited);
    let unchanged = gui.patch_prompt(patch(2, Some("蓝色\n水彩"), None), Gui)?;
    assert!(!unchanged.changed_since(2));
    assert_eq!(unchanged, edited);
    for invalid in [
        patch(2, None, None),
        patch(2, Some("bad\0text"), None),
        patch(2, Some("保留"), Some(&"坏".repeat(5500))),
    ] {
        assert!(agent.patch_prompt(invalid, Agent).is_err());
    }
    assert_eq!(agent.prompt_snapshot()?, edited);
    assert!(agent.prompt_changes(2)?.events.is_empty());
    let cleared = gui.patch_prompt(patch(2, None, Some("")), Gui)?;
    assert_eq!(cleared.positive, edited.positive);
    assert!(cleared.negative.is_empty());
    let event = to_value(&agent.prompt_changes(1)?.events[0])?;
    assert_eq!(
        event,
        json!({"version":"2","positive":"蓝色\n水彩","negative":"噪点","origin":"agent","undoOf":null})
    );
    Ok(())
}

#[test]
fn exact_prompt_undo_survives_restart_but_never_undoes_another_domain() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("studio.sqlite");
    let mut host = Store::open(&db)?;
    let before = host.prompt_snapshot()?;
    let edit = host.patch_prompt(patch(0, Some("镜头"), None), Agent)?;
    assert_eq!(edit.undo_version, Some(1));
    host.apply(1, Command::AddScene, Gui)?;
    assert_eq!(host.prompt_snapshot()?.undo_version, None);
    assert!(host.undo_prompt(2, 2, Gui).is_err());
    assert!(host.undo_prompt(2, 1, Gui).is_err());
    assert_eq!(host.snapshot()?.board.scenes().len(), 1);
    assert!(host.events(2)?.is_empty());
    host.apply(2, Command::UndoRevision { version: 2 }, Gui)?;
    drop(host);
    let mut gui = Store::open(&db)?;
    assert_eq!(gui.prompt_snapshot()?.undo_version, Some(1));
    assert_eq!(
        gui.undo_prompt(1, 1, Gui).unwrap_err().kind(),
        ErrorKind::WouldBlock
    );
    let undo = gui.undo_prompt(3, 1, Gui)?;
    assert_eq!(undo.positive, before.positive);
    assert_eq!(undo.undo_version, None);
    assert_eq!(
        to_value(&gui.prompt_changes(3)?)?["events"][0]["undoOf"],
        "1"
    );
    assert!(gui.undo_prompt(4, 1, Gui).is_err());
    assert!(gui.events(4)?.is_empty());
    Ok(())
}

#[test]
fn cursor_follows_unrelated_pages_and_resets_on_missing_or_future_history() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("studio.sqlite");
    let mut host = Store::open(&db)?;
    for v in 0..128 {
        host.apply(
            v,
            Command::Select {
                selected: Some(Selection {
                    scene: None,
                    panel: (v % 2 + 1) as usize,
                }),
            },
            Gui,
        )?;
    }
    host.patch_prompt(patch(128, Some("最后一笔"), None), Agent)?;
    let first = host.prompt_changes(0)?;
    assert!(first.events.is_empty());
    assert!(first.has_more && !first.reset);
    assert_eq!(first.next_version, 128);
    assert_eq!(first.snapshot.version, 129);
    let second = Store::open(&db)?.prompt_changes(first.next_version)?;
    assert!(!second.has_more && !second.reset);
    assert_eq!(second.events.len(), 1);
    assert_eq!(second.events[0].version, 129);
    assert_eq!(second.snapshot, first.snapshot);
    let tail = host.prompt_changes(second.next_version)?;
    assert!(tail.events.is_empty() && !tail.has_more && !tail.reset);
    assert!(host.prompt_changes(-1).is_err());
    assert!(host.prompt_changes(130)?.reset);
    Connection::open(&db)
        .unwrap()
        .execute("DELETE FROM events WHERE version=128", [])
        .unwrap();
    let reset = host.prompt_changes(127)?;
    assert!(reset.reset && reset.events.is_empty() && !reset.has_more);
    assert_eq!(reset.next_version, reset.snapshot.version);
    assert_eq!(reset.snapshot.positive, "最后一笔");
    Ok(())
}

#[test]
fn failed_event_or_overflow_rolls_back_both_state_and_undo() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("studio.sqlite");
    let mut host = Store::open(&db)?;
    let first = host.patch_prompt(patch(0, Some("不丢失"), None), Gui)?;
    let raw = Connection::open(&db).unwrap();
    raw.execute_batch(
        "CREATE TRIGGER fail BEFORE INSERT ON events BEGIN SELECT RAISE(ABORT,'fail'); END;",
    )
    .unwrap();
    assert!(
        host.patch_prompt(patch(1, Some("未提交"), None), Agent)
            .is_err()
    );
    assert!(host.undo_prompt(1, 1, Agent).is_err());
    assert_eq!(host.prompt_snapshot()?, first);
    assert!(host.prompt_changes(1)?.events.is_empty());
    raw.execute_batch("DROP TRIGGER fail; UPDATE events SET version=9223372036854775807, event=replace(event,'\"version\":1','\"version\":9223372036854775807');").unwrap();
    let high = host.prompt_snapshot()?;
    assert_eq!(to_value(&high)?["undoVersion"], i64::MAX.to_string());
    assert!(
        host.patch_prompt(patch(i64::MAX, Some("越界"), None), Agent)
            .is_err()
    );
    assert_eq!(host.prompt_snapshot()?, high);
    assert!(host.prompt_changes(i64::MAX)?.events.is_empty());
    Ok(())
}

#[test]
fn simultaneous_prompt_edits_produce_one_winner_and_never_mix_fields() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("studio.sqlite");
    let reader = Store::open(&db)?;
    let gate = Arc::new(Barrier::new(2));
    let writers = [(Agent, "助手"), (Gui, "本人")].map(|(origin, input)| {
        let mut writer = Store::open(&db).unwrap();
        let gate = gate.clone();
        std::thread::spawn(move || {
            gate.wait();
            writer.patch_prompt(patch(0, Some(input), Some(input)), origin)
        })
    });
    let replies = writers.map(|job| job.join().unwrap());
    assert_eq!(replies.iter().filter(|r| r.is_ok()).count(), 1);
    assert!(
        replies
            .iter()
            .any(|r| r.as_ref().is_err_and(|e| e.kind() == ErrorKind::WouldBlock))
    );
    let result = reader.prompt_changes(0)?;
    assert_eq!(result.events.len(), 1);
    assert_eq!(result.snapshot.version, 1);
    assert_eq!(result.snapshot.positive, result.snapshot.negative);
    assert_eq!(result.snapshot.positive, result.events[0].positive);
    Ok(())
}

#[test]
fn corrupted_event_cannot_redirect_cli_or_prompt_cursor() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("studio.sqlite");
    let mut host = Store::open(&db)?;
    host.patch_prompt(patch(0, Some("保留"), None), Gui)?;
    Connection::open(&db)
        .unwrap()
        .execute("UPDATE events SET version=2 WHERE version=1", [])
        .unwrap();
    assert_eq!(
        host.prompt_changes(0).unwrap_err().kind(),
        ErrorKind::InvalidData
    );
    assert_eq!(host.events(0).unwrap_err().kind(), ErrorKind::InvalidData);
    Ok(())
}

#[test]
fn inconsistent_inverse_never_replaces_operator_text_or_board() -> Result<()> {
    for (version, corruption) in [
        // A storyboard inverse redirected to a syntactically valid prompt.
        (
            2,
            "UPDATE events SET inverse=(SELECT inverse FROM events WHERE version=1) WHERE version=2",
        ),
        // A prompt inverse redirected to another domain.
        (
            3,
            "UPDATE events SET inverse=(SELECT inverse FROM events WHERE version=2) WHERE version=3",
        ),
        (
            3,
            "UPDATE events SET event=json_set(event,'$.version',1) WHERE version=3",
        ),
        (
            3,
            "UPDATE events SET event=json_set(event,'$.undo_of',1) WHERE version=3",
        ),
        // Unversioned manual edit, either side of the pair.
        (
            3,
            "UPDATE studio SET payload=json_set(payload,'$.positive','本地正向输入')",
        ),
        (
            3,
            "UPDATE studio SET payload=json_set(payload,'$.negative','本地负向输入')",
        ),
    ] {
        let dir = tempfile::tempdir()?;
        let db = dir.path().join("studio.sqlite");
        let mut host = Store::open(&db)?;
        host.patch_prompt(patch(0, Some("初稿"), Some("留白")), Gui)?;
        host.apply(1, Command::AddScene, Gui)?;
        if version == 3 {
            host.patch_prompt(patch(2, Some("本人手改"), None), Gui)?;
        }
        Connection::open(&db)
            .unwrap()
            .execute(corruption, [])
            .unwrap();
        let saved = host.snapshot()?;
        let bytes = std::fs::read(&db)?;
        assert_eq!(
            host.undo_prompt(version, version, Gui).unwrap_err().kind(),
            ErrorKind::InvalidData
        );
        assert_eq!(
            host.apply(version, Command::Undo, Cli).unwrap_err().kind(),
            ErrorKind::InvalidData
        );
        assert!(host.events(version)?.is_empty());
        assert_eq!(std::fs::read(&db)?, bytes);
        assert_eq!(host.snapshot()?.text, saved.text);
        assert_eq!(host.snapshot()?.board, saved.board);
    }
    Ok(())
}
