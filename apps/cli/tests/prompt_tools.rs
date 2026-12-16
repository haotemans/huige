//! Run the real headless CLI with an isolated portable data root and synthetic prompts.
use huige_core::sync::{Command as Edit, Origin, PromptPatch, Store};
use serde_json::{Value, json};
use std::{
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

struct Host {
    dir: tempfile::TempDir,
    exe: PathBuf,
}

impl Host {
    fn new() -> anyhow::Result<Self> {
        let dir = tempfile::tempdir()?;
        let source = Path::new(env!("CARGO_BIN_EXE_huige-cli"));
        let exe = dir.path().join(source.file_name().unwrap());
        std::fs::copy(source, &exe)?;
        std::fs::write(dir.path().join("portable.flag"), "test")?;
        let root = Command::new(&exe).arg("--data-dir").output()?;
        assert!(root.status.success());
        assert_eq!(
            String::from_utf8(root.stdout)?.trim_end(),
            dir.path().join("data").to_string_lossy()
        );
        Ok(Self { dir, exe })
    }

    fn db(&self) -> PathBuf {
        self.dir.path().join("data/projects/storyboard.sqlite")
    }

    fn run(&self, args: &[&str], stdin: &[u8]) -> Output {
        let mut child = Command::new(&self.exe)
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .arg("agent")
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(stdin).unwrap();
        child.wait_with_output().unwrap()
    }

    fn call(&self, value: &Value) -> Output {
        self.run(
            &["tool-call", "-", "--prompt-only"],
            &serde_json::to_vec(value).unwrap(),
        )
    }
}

fn ok(output: Output) -> Value {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

fn rejected(output: Output) {
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(!String::from_utf8_lossy(&output.stderr).contains("private-test"));
}

fn read() -> Value {
    json!({"name":"read_current_prompt","arguments":{}})
}

#[test]
fn host_must_choose_the_profile_and_it_never_bootstraps_or_migrates() -> anyhow::Result<()> {
    let host = Host::new()?;
    let tools = ok(host.run(&["tools", "--prompt-only"], b""));
    assert_eq!(tools.as_array().unwrap().len(), 2);
    assert_eq!(tools[0]["name"], "read_current_prompt");
    assert_eq!(tools[1]["name"], "preview_prompt_draft");
    assert_eq!(
        tools[1]["parameters"]["required"],
        json!(["expectedVersion", "model", "positive"])
    );
    let original = ok(host.run(&["tools"], b""));
    assert_eq!(original, huige_core::agent_tools::tool_registry());
    rejected(host.run(&["tool-call", &read().to_string()], b""));
    rejected(host.run(&["tool-call", "-"], b""));
    rejected(host.run(&["tool-call", "-", "--prompt-only", "--approve"], b""));
    rejected(host.run(
        &["tool-call", "-", "--prompt-only"],
        &vec![b' '; 256 * 1024 + 1],
    ));
    rejected(host.call(&read()));
    assert!(!host.dir.path().join("data").exists());

    let db = host.db();
    std::fs::create_dir_all(db.parent().unwrap())?;
    std::fs::write(&db, b"")?;
    rejected(host.call(&read()));
    assert_eq!(std::fs::metadata(&db)?.len(), 0);
    // A valid but as-yet unsaved studio must not return the default example text.
    drop(Store::open(&db)?);
    let before = std::fs::read(&db)?;
    rejected(host.call(&read()));
    assert_eq!(std::fs::read(&db)?, before);
    Ok(())
}

#[test]
fn prompt_only_observes_saved_edits_checks_versions_and_leaves_no_side_effects()
-> anyhow::Result<()> {
    let host = Host::new()?;
    let db = host.db();
    let mut gui = Store::open(&db)?;
    gui.apply(
        0,
        Edit::Dialogue {
            panel: 1,
            text: "private-test: irrelevant dialogue".into(),
        },
        Origin::Gui,
    )?;
    gui.patch_prompt(
        PromptPatch {
            expected_version: 1,
            positive: Some("雨后".into()),
            negative: Some("保留".into()),
        },
        Origin::Gui,
    )?;
    let snapshot = ok(host.call(&read()));
    assert_eq!(
        snapshot,
        json!({"status":"current_prompt","version":"2","positive":"雨后","negative":"保留"})
    );
    let mut draft = json!({"name":"preview_prompt_draft","arguments":{
        "expectedVersion": snapshot["version"], "model":"anima","positive":"  雨后街道  "
    }});
    let before = std::fs::read(&db)?;
    assert_eq!(
        ok(host.call(&draft)),
        json!({
            "status":"preview","version":"2","model":"anima","positive":"雨后街道"
        })
    );
    rejected(host.call(&json!({"name":"read_current_prompt","arguments":[]})));
    rejected(host.call(&json!(["read_current_prompt", {}])));
    rejected(host.call(&json!({"name":"read_selected_panel","arguments":{}})));
    rejected(host.call(&json!({"name":"generate_image","arguments":{}})));
    rejected(host.call(&json!({"name":"read_current_prompt","arguments":{"private-test":true}})));
    assert_eq!(std::fs::read(&db)?, before);
    assert!(gui.events(2)?.is_empty());

    gui.patch_prompt(
        PromptPatch {
            expected_version: 2,
            positive: Some("用户手改".into()),
            negative: None,
        },
        Origin::Gui,
    )?;
    let before = std::fs::read(&db)?;
    rejected(host.call(&draft));
    assert_eq!(ok(host.call(&read()))["positive"], "用户手改");
    draft["arguments"]["expectedVersion"] = json!("3");
    draft["arguments"]["negative"] = json!("");
    assert_eq!(ok(host.call(&draft))["negative"], "");
    assert_eq!(gui.prompt_snapshot()?.negative, "保留");
    assert!(gui.events(3)?.is_empty());
    assert_eq!(std::fs::read(&db)?, before);
    assert_eq!(std::fs::read_dir(db.parent().unwrap())?.count(), 1);
    Ok(())
}
