//! Host-side Core and actual headless CLI against one synthetic portable data directory.
//! This is not a desktop rendering / IME test, nor an authorization grant to an Agent.
use huige_core::sync::{Origin, PromptPatch, Store};
use serde_json::Value;
use std::{io::ErrorKind, path::Path, process::Command};

#[test]
fn headless_cli_and_prompt_host_share_versions_and_undo() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let source = Path::new(env!("CARGO_BIN_EXE_huige-cli"));
    let exe = dir.path().join(source.file_name().unwrap());
    std::fs::copy(source, &exe)?;
    std::fs::write(dir.path().join("portable.flag"), "test")?;
    let path = Command::new(&exe).arg("--data-dir").output()?;
    let root = dir.path().join("data");
    assert!(path.status.success());
    assert_eq!(
        String::from_utf8(path.stdout)?.trim_end(),
        root.to_string_lossy()
    );
    let run = |args: &[&str]| {
        Command::new(&exe)
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .arg("agent")
            .args(args)
            .output()
            .unwrap()
    };
    let read = |args: &[&str]| -> Value {
        let result = run(args);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        serde_json::from_slice(&result.stdout).unwrap()
    };

    let mut host = Store::open(&root.join("projects/storyboard.sqlite"))?;
    host.patch_prompt(
        PromptPatch {
            expected_version: 0,
            positive: Some("我的输入".into()),
            negative: Some("保留".into()),
        },
        Origin::Gui,
    )?;
    let cli_snapshot = read(&["snapshot"]);
    assert_eq!(cli_snapshot["text"]["positive"], "我的输入");
    assert_eq!(cli_snapshot["version"], 1);
    let update = r#"{"op":"prompt","positive":"CLI 修改","negative":"保留"}"#;
    assert!(!run(&["apply", "1", update]).status.success());
    assert!(host.prompt_changes(1)?.events.is_empty());
    // Explicit synthetic fixture approval, never a production CLI permission boundary.
    assert_eq!(read(&["apply", "1", update, "--approve"])["version"], 2);
    let delta = host.prompt_changes(1)?;
    assert_eq!(delta.events.len(), 1);
    assert!(matches!(delta.events[0].origin, Origin::Cli));
    assert_eq!(delta.snapshot.positive, "CLI 修改");
    let stale = PromptPatch {
        expected_version: 1,
        positive: Some("过期稿".into()),
        negative: None,
    };
    assert_eq!(
        host.patch_prompt(stale, Origin::Agent).unwrap_err().kind(),
        ErrorKind::WouldBlock
    );
    assert!(!run(&["apply", "1", update, "--approve"]).status.success());
    assert!(host.events(2)?.is_empty());
    host.patch_prompt(
        PromptPatch {
            expected_version: 2,
            positive: Some("助手修改".into()),
            negative: None,
        },
        Origin::Agent,
    )?;
    let agent = read(&["events", "2"]);
    assert_eq!(agent["origin"], "agent");
    assert_eq!(agent["change"]["edit"]["positive"], "助手修改");
    assert_eq!(agent["change"]["edit"]["negative"], "保留");
    drop(host);
    assert_eq!(read(&["snapshot"])["version"], 3);
    let restored =
        Store::open(&root.join("projects/storyboard.sqlite"))?.undo_prompt(3, 3, Origin::Gui)?;
    assert_eq!(restored.positive, "CLI 修改");
    assert_eq!(read(&["events", "3"])["undo_of"], 3);
    Ok(())
}
