//! Each call runs in a fresh process, without a display or a user database.
use serde_json::{Value, json};
use std::process::Command;
#[test]
fn headless_selection_approval_and_cursor() {
    let dir = tempfile::tempdir().unwrap();
    let source = std::path::Path::new(env!("CARGO_BIN_EXE_huige-cli"));
    let exe = dir.path().join(source.file_name().unwrap());
    std::fs::copy(source, &exe).unwrap();
    std::fs::write(dir.path().join("portable.flag"), "Huige test").unwrap();
    let raw = Command::new(&exe).arg("--data-dir").output().unwrap();
    assert!(raw.status.success());
    assert_eq!(
        String::from_utf8(raw.stdout).unwrap().trim_end(),
        dir.path().join("data").display().to_string()
    );
    let run = |args: &[&str]| {
        Command::new(&exe)
            .env_remove("DISPLAY")
            .env_remove("WAYLAND_DISPLAY")
            .args(["agent"])
            .args(args)
            .output()
            .unwrap()
    };
    let read = |args: &[&str]| -> Value {
        let out = run(args);
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).unwrap()
    };
    let tool = [
        "tool-call",
        r#"{"name":"read_selected_panel","arguments":{}}"#,
    ];
    assert!(!run(&tool).status.success());
    let select = r#"{"op":"select","selected":{"panel":3}}"#;
    assert!(!run(&["apply", "0", select]).status.success());
    assert_eq!(read(&["snapshot"])["version"], 0);
    read(&["apply", "0", select, "--approve"]);
    read(&[
        "apply",
        "1",
        r#"{"op":"dialogue","panel":3,"text":"雨停了"}"#,
        "--approve",
    ]);
    assert_eq!(
        read(&tool),
        json!({"status":"panel","panel":3,"revision":1,"text":"雨停了"})
    );
    assert_eq!(read(&["events", "1"])["version"], 2);
    assert!(
        !run(&["apply", "1", r#"{"op":"undo"}"#, "--approve"])
            .status
            .success()
    );
    assert_eq!(read(&["snapshot"])["version"], 2);
    for (version, command) in [
        ("2", r#"{"op":"add_scene"}"#),
        ("3", r#"{"op":"add_scene"}"#),
        ("4", r#"{"op":"note","scene":1,"panel":1,"text":"第一幕"}"#),
        ("5", r#"{"op":"note","scene":2,"panel":1,"text":"第二幕"}"#),
        ("6", r#"{"op":"select","selected":{"scene":2,"panel":1}}"#),
    ] {
        read(&["apply", version, command, "--approve"]);
    }
    assert_eq!(
        read(&tool),
        json!({"status":"story_panel","scene":2,"panel":1,"note":"第二幕","version":7})
    );
    let target = r#"{"op":"undo_revision","version":5}"#;
    assert!(!run(&["apply", "7", target, "--approve"]).status.success());
    assert_eq!(read(&tool)["note"], "第二幕");
    let target = r#"{"op":"undo_revision","version":6}"#;
    assert!(!run(&["apply", "7", target]).status.success());
    read(&["apply", "7", target, "--approve"]);
    assert_eq!(read(&["events", "7"])["undo_of"], 6);
    assert_eq!(read(&tool)["note"], "");
    assert_eq!(
        read(&["snapshot"])["board"]["scenes"][0]["panels"][0],
        "第一幕"
    );
    let proposal = read(&["comic-note", "stage", "8", "2", "1", "已确认才写"]);
    let id = proposal["id"].as_i64().unwrap().to_string();
    assert_eq!(read(&["comic-note", "pending"])["id"], proposal["id"]);
    assert_eq!(read(&["snapshot"])["version"], 8);
    assert!(!run(&["comic-note", "approve", "8", &id]).status.success());
    assert_eq!(read(&tool)["note"], "");
    let receipt = read(&["comic-note", "approve", "8", &id, "--approve"]);
    assert_eq!(receipt["applied_version"], 9);
    assert_eq!(
        read(&["comic-note", "approve", "8", &id, "--approve"]),
        receipt
    );
    assert_eq!(read(&["comic-note", "receipt", &id]), receipt);
    assert!(read(&["comic-note", "pending"]).is_null());
    assert_eq!(read(&tool)["note"], "已确认才写");
    assert_eq!(
        read(&["comic-note", "undo", "9", &id, "--approve"])["undone"],
        true
    );
    assert_eq!(read(&tool)["note"], "");
}
