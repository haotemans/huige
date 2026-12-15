use std::process::Command;

#[test]
fn bundled_presets_work_without_an_installed_database() {
    let query = |version: &str| {
        Command::new(env!("CARGO_BIN_EXE_huige-cli"))
            .args(["tag", "artist-presets", version, "ciloranko"])
            .output()
            .unwrap()
    };
    for version in ["5", "4.5"] {
        let output = query(version);
        assert!(output.status.success());
        let rows: Vec<serde_json::Value> = serde_json::from_slice(&output.stdout).unwrap();
        assert!(!rows.is_empty());
        for row in rows {
            assert_eq!(row["version"], version);
            assert!(row["prompt"].as_str().unwrap().contains("ciloranko"));
        }
    }
    assert!(!query("4").status.success());
}
