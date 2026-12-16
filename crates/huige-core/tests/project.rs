use huige_core::{
    model::{Backend, Cost, CostUnit},
    project::{ProjectKind, ProjectScope, preview_import},
    prompt_writer::PromptModel,
    sync::{
        Origin, Store,
        generation::{GenerationIntent, GenerationKey},
    },
};
use std::{collections::HashSet, io::ErrorKind};

const MANIFEST: &[u8] = br#"{
    "version":1,"project_id":"art-1","kind":"illustration",
    "sessions":[
        {"session_id":"first","asset_ids":["asset-b","shared","asset-b"]},
        {"session_id":"other","asset_ids":["shared","private-other"]}
    ]
}"#;

fn visible() -> HashSet<String> {
    HashSet::from(["shared".into(), "asset-b".into()])
}

#[test]
fn preview_counts_dependencies_without_importing_or_merging_history() {
    let available = visible();
    let preview = preview_import(MANIFEST, &HashSet::new(), &available).unwrap();
    assert_eq!(preview.project_id, "art-1");
    assert_eq!(preview.kind, ProjectKind::Illustration);
    assert_eq!(
        (preview.sessions, preview.references, preview.unique_assets),
        (2, 5, 3)
    );
    assert_eq!(preview.unresolved_asset_ids, ["private-other"]);
    let existing = HashSet::from(["art-1".into()]);
    assert_eq!(
        preview_import(MANIFEST, &existing, &available)
            .unwrap_err()
            .kind(),
        ErrorKind::AlreadyExists
    );
    let comic = br#"{"version":1,"project_id":"comic-1","kind":"comic","sessions":[{"session_id":"first","asset_ids":["shared"]}]}"#;
    assert_eq!(
        preview_import(comic, &existing, &available).unwrap().kind,
        ProjectKind::Comic
    );
    assert_eq!(
        ProjectScope::new(ProjectKind::Comic, "comic-1", "first")
            .unwrap()
            .session_assets(comic, &available)
            .unwrap(),
        ["shared"]
    );
}

#[test]
fn only_the_bound_session_with_explicitly_available_assets_is_projected() {
    let scope = ProjectScope::new(ProjectKind::Illustration, "art-1", "first").unwrap();
    assert_eq!(
        scope.session_assets(MANIFEST, &visible()).unwrap(),
        ["asset-b", "shared", "asset-b"]
    );
    assert!(scope.session_assets(MANIFEST, &HashSet::new()).is_err());
    for (kind, project, session) in [
        (ProjectKind::Comic, "art-1", "first"),
        (ProjectKind::Illustration, "art-2", "first"),
        (ProjectKind::Illustration, "Art-1", "first"),
        (ProjectKind::Illustration, "art-1", "other"),
        (ProjectKind::Illustration, "art-1", "missing"),
    ] {
        let scope = ProjectScope::new(kind, project, session).unwrap();
        let err = scope.session_assets(MANIFEST, &visible()).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::PermissionDenied);
        assert!(!err.to_string().contains("private-other"));
    }
}

#[test]
fn reject_unknown_fields_collisions_and_positional_tuples() {
    let original = std::str::from_utf8(MANIFEST).unwrap();
    for malformed in [
        original.replace("\"first\"", "\"other\""),
        original.replace("\"first\"", "\"../other\""),
        original.replace("private-other", "files/other.png"),
        original.replace("\"kind\"", "\"secret-data\":true,\"kind\""),
        original.replace(
            "\"asset_ids\"",
            "\"endpoint\":\"secret-data\",\"asset_ids\"",
        ),
        original.replace("\"version\":1", "\"version\":1,\"version\":1"),
        original.replace("illustration", "assets"),
        original.replace(r#""illustration""#, r#"{"illustration":null}"#),
        original.replace("\"version\":1", "\"version\":2"),
        r#"[1,"art-1","illustration",[{"session_id":"first","asset_ids":[]}]]"#.to_owned(),
        r#"{"version":1,"project_id":"art-1","kind":"comic","sessions":[["first",[]]]}"#.to_owned(),
    ] {
        let err = preview_import(malformed.as_bytes(), &HashSet::new(), &visible()).unwrap_err();
        assert!(!err.to_string().contains("secret-data"));
    }
}

#[test]
fn bounds_are_applied_to_the_entire_manifest_before_projection() {
    let mut input = serde_json::from_slice::<serde_json::Value>(MANIFEST).unwrap();
    let read = |data: &serde_json::Value| {
        preview_import(
            &serde_json::to_vec(data).unwrap(),
            &HashSet::new(),
            &visible(),
        )
    };
    input["sessions"][0]["asset_ids"] = serde_json::json!(vec!["shared"; 8190]);
    assert_eq!(read(&input).unwrap().references, 8192);
    input["sessions"][1]["asset_ids"] = serde_json::json!(["a", "b", "c"]);
    assert!(read(&input).is_err());
    input["sessions"] = serde_json::json!([]);
    assert!(read(&input).is_err());
    input["sessions"] = (0..513)
        .map(|i| serde_json::json!({"session_id":i.to_string(),"asset_ids":[]}))
        .collect();
    assert!(read(&input).is_err());
    let mut padded = MANIFEST.to_vec();
    padded.resize(512 * 1024 + 1, b' ');
    assert!(preview_import(&padded, &HashSet::new(), &visible()).is_err());
}

#[test]
fn scoped_queue_replays_after_restart_without_writing_workspace() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("studio.sqlite");
    let mut db = Store::open(&path).unwrap();
    let shot = db.prompt_snapshot().unwrap();
    let budget = Cost {
        amount: 0,
        unit: CostUnit::UsdMicros,
    };
    let scope = ProjectScope::new(ProjectKind::Illustration, "art-1", "first").unwrap();
    for (project, session, operation) in [
        (scope.project_id(), scope.session_id(), "mine"),
        ("art-2", "first", "different-project"),
        ("art-1", "other", "different-session"),
    ] {
        let intent = GenerationIntent {
            key: GenerationKey {
                project_id: project.into(),
                session_id: session.into(),
                operation_id: operation.into(),
            },
            focus_revision: 1,
            prompt_version: shot.version,
            positive: shot.positive.clone(),
            negative: shot.negative.clone(),
            prompt_model: PromptModel::Anima,
            model_id: "synthetic".into(),
            backend: Backend::RustNative,
            quote: budget,
            credit_pool: None,
        };
        db.queue_generation(&intent, budget, Origin::Gui).unwrap();
    }
    drop(db);
    let reader = Store::open(&path).unwrap();
    let changes = scope.generation_changes(&reader, 0).unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].operation_id, "mine");
    assert!(
        scope
            .generation_changes(&reader, changes[0].sequence)
            .unwrap()
            .is_empty()
    );
    assert!(scope.generation_changes(&reader, -1).is_err());
    assert_eq!(reader.prompt_snapshot().unwrap(), shot);
    assert!(reader.events(0).unwrap().is_empty());
}
