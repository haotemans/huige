//! Isolated local recovery. No GUI, user files, Agent, network or paid services.
use huige_core::sync::{Origin, PromptPatch, Store, prompt_recovery::Relation};
use rusqlite::Connection;
use std::{io::ErrorKind, process::Command};

type Result = std::result::Result<(), Box<dyn std::error::Error>>;

fn edit(version: i64, text: &str) -> PromptPatch {
    PromptPatch {
        expected_version: version,
        positive: Some(text.into()),
        negative: None,
    }
}

fn blocked<T>(outcome: std::io::Result<T>) {
    assert!(matches!(outcome, Err(e) if e.kind() == ErrorKind::WouldBlock));
}

#[test]
fn reopening_after_process_exit_only_previews_dirty_input() -> Result {
    // Only open a newly created *synthetic* fixture in this child.
    if let Some(dir) = std::env::var_os("HUIGE_RECOVERY_CHILD") {
        assert_eq!(
            std::env::current_dir()?.canonicalize()?,
            std::path::Path::new(&dir).canonicalize()?
        );
        assert!(std::path::Path::new("test-studio.sqlite").is_file());
        let mut child = Store::open(std::path::Path::new("test-studio.sqlite"))?;
        let mut writer = child.prompt_checkpoint_writer()?;
        let base = writer.base().version;
        child.checkpoint_prompt(&mut writer, 1, edit(base, "未提交🚋\n雨中"))?;
        // Skip destructors. This is not a power failure or an IME acceptance test.
        std::process::exit(42);
    }
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("test-studio.sqlite");
    let before = Store::open(&path)?.prompt_snapshot()?;
    let status = Command::new(std::env::current_exe()?)
        .args([
            "--exact",
            "reopening_after_process_exit_only_previews_dirty_input",
        ])
        .env("HUIGE_RECOVERY_CHILD", dir.path().canonicalize()?)
        .current_dir(dir.path())
        .status()?;
    assert_eq!(status.code(), Some(42));
    let mut db = Store::open(&path)?;
    let tickets = db.prompt_checkpoints(None)?;
    assert_eq!(tickets.len(), 1);
    let key = &tickets[0];
    let preview = db.preview_prompt_checkpoint(key)?;
    assert_eq!(preview.relation, Relation::SameBase);
    assert_eq!(preview.positive.as_deref(), Some("未提交🚋\n雨中"));
    assert!(preview.negative.is_none());
    assert_eq!(db.prompt_snapshot()?, before);
    assert!(db.prompt_changes(0)?.events.is_empty());
    assert!(db.events(0)?.is_empty());
    assert!(!db.changed(0)?);
    // Ordinary explicit host edit only; preview never executes a command.
    let after = db.patch_prompt(
        PromptPatch {
            expected_version: preview.base_version,
            positive: preview.positive,
            negative: preview.negative,
        },
        Origin::Gui,
    )?;
    assert_eq!(after.version, 1);
    assert_eq!(
        db.preview_prompt_checkpoint(key)?.relation,
        Relation::SameText
    );
    assert_eq!(db.prompt_checkpoints(None)?.len(), 1);
    db.discard_prompt_checkpoint(key)?;
    assert!(db.prompt_checkpoints(None)?.is_empty());
    assert_eq!(db.prompt_snapshot()?, after);
    assert_eq!(db.undo_prompt(1, 1, Origin::Gui)?.positive, before.positive);
    Ok(())
}

#[test]
fn stale_or_reset_head_never_rebases_the_draft() -> Result {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("studio.sqlite");
    let mut window = Store::open(&path)?;
    let mut agent = Store::open(&path)?;
    let mut writer = window.prompt_checkpoint_writer()?;
    let base = writer.base().clone();
    let head = agent.patch_prompt(edit(base.version, "新版本"), Origin::Agent)?;
    // Even changes arriving before the first checkpoint cannot silently rebase input.
    let key = window.checkpoint_prompt(&mut writer, 1, edit(base.version, ""))?;
    let preview = window.preview_prompt_checkpoint(&key)?;
    assert_eq!(preview.relation, Relation::Diverged);
    assert_eq!(preview.positive.as_deref(), Some(""));
    assert_eq!(preview.base_version, base.version);
    blocked(window.patch_prompt(edit(preview.base_version, ""), Origin::Gui));
    assert_eq!(window.prompt_snapshot()?, head);
    agent.undo_prompt(head.version, head.version, Origin::Agent)?;
    assert_eq!(window.prompt_snapshot()?.positive, base.positive);
    assert_eq!(
        window.preview_prompt_checkpoint(&key)?.relation,
        Relation::Diverged
    );
    assert_eq!(window.events(0)?.len(), 2);
    Ok(())
}

#[test]
fn independent_editors_workspaces_and_delayed_saves_are_isolated() -> Result {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("a.sqlite");
    let mut a = Store::open(&path)?;
    let mut a2 = Store::open(&path)?;
    let mut b = Store::open(&dir.path().join("b.sqlite"))?;
    let mut left = a.prompt_checkpoint_writer()?;
    let mut right = a2.prompt_checkpoint_writer()?;
    let mut other = b.prompt_checkpoint_writer()?;
    blocked(b.checkpoint_prompt(&mut left, 1, edit(0, "不应泄漏")));
    let old = a.checkpoint_prompt(&mut left, 1, edit(0, "左"))?;
    let different = b.checkpoint_prompt(&mut other, 1, edit(0, "其他工作室"))?;
    assert_eq!(old.id(), different.id());
    blocked(b.preview_prompt_checkpoint(&old));
    blocked(b.discard_prompt_checkpoint(&old));
    let right_key = a2.checkpoint_prompt(&mut right, 1, edit(0, "右"))?;
    let latest = a.checkpoint_prompt(&mut left, 3, edit(0, "左新"))?;
    blocked(a.checkpoint_prompt(&mut left, 2, edit(0, "迟到")));
    blocked(a.checkpoint_prompt(&mut left, 3, edit(0, "重复")));
    blocked(a.checkpoint_prompt(&mut left, 4, edit(1, "错误版本")));
    blocked(a2.discard_prompt_checkpoint(&old));
    blocked(a2.preview_prompt_checkpoint(&old));
    assert_eq!(
        a2.preview_prompt_checkpoint(&latest)?.positive.as_deref(),
        Some("左新")
    );
    assert_eq!(
        a.preview_prompt_checkpoint(&right_key)?.positive.as_deref(),
        Some("右")
    );
    a2.discard_prompt_checkpoint(&latest)?;
    blocked(a.checkpoint_prompt(&mut left, 4, edit(0, "不应复活")));
    assert_eq!(a.prompt_checkpoints(None)?.len(), 1);
    assert_eq!(b.prompt_checkpoints(None)?.len(), 1);
    Ok(())
}

#[test]
fn failure_rolls_back_and_redacts_malformed_content() -> Result {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("studio.sqlite");
    let mut store = Store::open(&path)?;
    let mut writer = store.prompt_checkpoint_writer()?;
    let key = store.checkpoint_prompt(&mut writer, 1, edit(0, "旧稿"))?;
    let db = Connection::open(&path)?;
    // Inject a failure *after* removing the previous row, before inserting its replacement.
    db.execute_batch(
        "CREATE TRIGGER reject_insert BEFORE INSERT ON prompt_checkpoints
        BEGIN SELECT RAISE(ABORT, 'synthetic failure'); END;",
    )?;
    assert!(
        store
            .checkpoint_prompt(&mut writer, 2, edit(0, "新稿"))
            .is_err()
    );
    assert_eq!(
        store.preview_prompt_checkpoint(&key)?.positive.as_deref(),
        Some("旧稿")
    );
    db.execute_batch("DROP TRIGGER reject_insert")?;
    assert!(
        store
            .checkpoint_prompt(&mut writer, 2, edit(0, &"x".repeat(262145)))
            .is_err()
    );
    let latest = store.checkpoint_prompt(&mut writer, 2, edit(0, "新稿"))?;
    assert_eq!(
        store
            .preview_prompt_checkpoint(&latest)?
            .positive
            .as_deref(),
        Some("新稿")
    );
    db.execute(
        "UPDATE prompt_checkpoints SET payload = ?1",
        [r#"{"DO_NOT_PRINT_THIS":1}"#],
    )?;
    blocked(store.checkpoint_prompt(&mut writer, 3, edit(0, "不应覆盖损坏记录")));
    let err = store.preview_prompt_checkpoint(&latest).err().unwrap();
    assert_eq!(err.kind(), ErrorKind::InvalidData);
    assert!(!err.to_string().contains("DO_NOT_PRINT_THIS"));
    assert_eq!(store.prompt_checkpoints(None)?.len(), 1);
    assert!(store.events(0)?.is_empty());
    Ok(())
}

#[test]
fn same_version_different_text_cannot_validate_a_candidate() -> Result {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("studio.sqlite");
    let mut studio = Store::open(&path)?;
    let mut writer = studio.prompt_checkpoint_writer()?;
    let mut edit = edit(0, "正向");
    edit.negative = Some("反向".into());
    let key = studio.checkpoint_prompt(&mut writer, 1, edit)?;
    // Synthetic inconsistent snapshot: another tool changed the text without
    // appending an event. Comparing only the version would misclassify this.
    let mut text = studio.snapshot()?.text;
    text.negative = String::from("其他内容");
    Connection::open(path)?.execute(
        "INSERT INTO studio VALUES(1,?)",
        [serde_json::to_string(&text)?],
    )?;
    assert_eq!(
        studio.preview_prompt_checkpoint(&key)?.relation,
        Relation::Diverged
    );
    assert_eq!(studio.prompt_snapshot()?.negative, "其他内容");
    Ok(())
}

#[test]
fn pagination_and_locked_preview_preserve_uncommitted_text() -> Result {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("studio.sqlite");
    let mut studio = Store::open(&path)?;
    let mut tickets = Vec::new();
    for i in 0..33 {
        let mut writer = studio.prompt_checkpoint_writer()?;
        let mut draft = edit(0, &format!("本机草稿 {i}"));
        if i == 0 {
            blocked(studio.checkpoint_prompt(&mut writer, 0, draft.clone()));
            draft.positive = None;
            assert!(
                studio
                    .checkpoint_prompt(&mut writer, 1, draft.clone())
                    .is_err()
            );
            draft.negative = Some("仅反向".into());
        }
        tickets.push(studio.checkpoint_prompt(&mut writer, 1, draft)?);
    }
    let page = studio.prompt_checkpoints(None)?;
    assert_eq!(page.len(), 32);
    let end = studio.prompt_checkpoints(Some(page[31].id()))?;
    assert!(end == tickets[..1]);
    assert!(studio.prompt_checkpoints(Some(end[0].id()))?.is_empty());
    let connection = Connection::open(&path)?;
    connection
        .execute_batch("BEGIN IMMEDIATE; UPDATE prompt_checkpoints SET payload='uncommitted';")?;
    let before = studio.preview_prompt_checkpoint(&end[0])?;
    assert_eq!(before.negative.as_deref(), Some("仅反向"));
    assert!(before.positive.is_none());
    connection.execute_batch("ROLLBACK")?;
    assert_eq!(studio.prompt_snapshot()?.version, 0);
    Ok(())
}
