use serde_json::{Value, json};
use std::process::Command;

// Synthetic 1×1 grayscale PNG, tEXt metadata with a missing seed, no real credentials.
const PNG: &[u8] = b"\
    \x89PNG\x0d\x0a\x1a\x0a\x00\x00\x00\x0dIHDR\x00\x00\x00\x01\x00\x00\x00\x01\x08\x00\x00\x00\x00:~\x9bU\
    \x00\x00\x00\x10tEXtSoftware\x00NovelAI\x85]\xad\xdf\
    \x00\x00\x00\x82tEXtComment\x00{\"prompt\":\"private-text\",\"uc\":\"\",\"width\":1,\"height\":1,\"steps\":21,\
    \"scale\":4,\"sampler\":\"k_euler\",\"api_key\":\"ignored-secret\"}\x88\x08ax\
    \x00\x00\x00\x0aIDATx\x9cc`\x00\x00\x00\x02\x00\x01H\xaf\xa4q\x00\x00\x00\x00IEND\xaeB`\x82";

#[test]
fn provenance_does_not_echo_prompts_paths_or_other_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("private-file-name.png");
    std::fs::write(&path, PNG).unwrap();
    let run = |action: &str| -> Value {
        let out = Command::new(env!("CARGO_BIN_EXE_huige-cli"))
            .args(["gallery", action])
            .arg(&path)
            .output()
            .unwrap();
        assert!(out.status.success());
        assert!(out.stderr.is_empty());
        serde_json::from_slice(&out.stdout).unwrap()
    };
    assert_eq!(
        run("provenance"),
        json!({
            "status":"novel_ai", "can_apply":false, "missing":["seed"],
            "unsupported":[], "dimensions_match":true
        })
    );
    assert_eq!(run("settings"), Value::Null);
    assert_eq!(std::fs::read(&path).unwrap(), PNG);
}
