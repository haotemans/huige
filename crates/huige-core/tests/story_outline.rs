use huige_core::{
    panel_canvas::{PanelCanvas, TextBox},
    project::{ProjectKind, ProjectScope},
    scene_plan::ScenePlan,
    storyboard::{
        Storyboard,
        outline::{Chapter, StoryOutline},
    },
    sync::{Command, Origin, Selection, Store},
};
use std::io::{ErrorKind, Result};

fn chapter(id: &str, scenes: &[&str]) -> Chapter {
    Chapter {
        id: id.into(),
        title: "站台".into(),
        scene_ids: scenes.iter().copied().map(String::from).collect(),
    }
}

fn scope() -> ProjectScope {
    ProjectScope::new(ProjectKind::Comic, "paper", "rough").unwrap()
}

#[test]
fn explicit_order_targets_the_original_scene_and_undo_preserves_legacy_json() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("legacy.sqlite");
    let raw = r#"{"scenes":[{"panels":["雨"]},{"panels":["雨"]}]}"#;
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE storyboard(id INTEGER PRIMARY KEY,payload TEXT NOT NULL)").unwrap();
    db.execute("INSERT INTO storyboard VALUES(1,?)", [raw]).unwrap();
    let read = Store::open(&path)?;
    let mut editor = Store::open(&path)?;
    let reviewed = editor.apply(
        0,
        Command::Select { selected: Some(Selection { scene: Some(2), panel: 1 }) },
        Origin::Gui,
    )?;
    let mut outline = StoryOutline::bind(
        &read,
        &scope(),
        &reviewed,
        vec!["east".into(), "west".into()],
        vec![chapter("one", &["east", "west"])],
    )?;
    outline.regroup(&scope(), vec![chapter("two", &["west"]), chapter("one", &["east"])])?;
    let view = outline.view(&scope())?;
    assert_eq!(view.chapters[0].id, "two");
    assert_eq!(view.selected_scene_id, Some("west"));
    let scene = view.scene(&view.chapters[0].scene_ids[0])?;
    assert_eq!(scene.scene_number(), 2);
    assert_eq!(view.scene("east")?.scene_number(), 1);
    assert_eq!(view.scene("no-scene").unwrap_err().kind(), ErrorKind::NotFound);
    assert!(read.events(view.version)?.is_empty());
    let proposed = editor.stage_comic_note(view.version, scene.scene_number(), 1, "雨停".into())?;
    let receipt = editor.approve_comic_note(view.version, proposed.id)?;
    let board = read.snapshot()?.board;
    assert_eq!(board.scenes()[0].panels[0], "雨");
    assert_eq!(board.scenes()[1].panels[0], "雨停");
    assert!(outline.view(&scope()).is_err());
    assert!(editor.stage_comic_note(view.version, scene.scene_number(), 1, "过期".into()).is_err());
    assert!(editor.pending_comic_note()?.is_none());
    editor.undo_comic_note(receipt.applied_version, receipt.id)?;
    let after: String =
        db.query_row("SELECT payload FROM storyboard WHERE id=1", [], |row| row.get(0)).unwrap();
    assert_eq!(after, raw);
    assert!(outline.view(&scope()).is_err(), "undo must not revive an old binding");
    Ok(())
}

#[test]
fn current_snapshot_includes_canvas_and_can_feed_scene_plans_without_editing() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(&dir.path().join("studio.sqlite"))?;
    let mut board = Storyboard::default();
    board.add_scene()?;
    board.set_panel_canvas(
        0,
        0,
        PanelCanvas {
            boxes: vec![TextBox { text: "出发".into(), x: 0, y: 0, w: 250 }],
            ..PanelCanvas::default()
        },
    )?;
    let reviewed = store.replace_board(0, board, Origin::Gui)?;
    let bind = |source: &_| {
        StoryOutline::bind(
            &store,
            &scope(),
            source,
            vec!["opening".into()],
            vec![chapter("chapter", &["opening"])],
        )
    };
    let mut different = store.snapshot()?;
    different.board.set_panel_canvas(0, 0, PanelCanvas::default())?;
    assert!(bind(&different).is_err());
    let outline = bind(&reviewed)?;
    let view = outline.view(&scope())?;
    assert_eq!(view.selected_scene_id, None);
    let scene = view.scene("opening")?;
    assert_eq!(scene.dialogue_in(0)[0].text, "出发");
    let plan = ScenePlan::new(scene, vec!["列车驶离".into()])?;
    let mut preview = reviewed.board.clone();
    let receipt = preview.apply_scene_plan(&plan)?;
    assert_eq!(preview.scenes()[0].panels.len(), 2);
    assert_eq!(store.snapshot()?.board, reviewed.board);
    preview.undo_scene_plan(&receipt)?;
    assert_eq!(preview, reviewed.board);
    Ok(())
}

#[test]
fn malformed_grouping_and_session_switch_leave_the_good_projection_unchanged() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(&dir.path().join("studio.sqlite"))?;
    let empty = store.snapshot()?;
    assert!(
        StoryOutline::bind(&store, &scope(), &empty, vec![], vec![])?.view(&scope())?.chapters.is_empty()
    );
    store.apply(0, Command::AddScene, Origin::Gui)?;
    let now = store.apply(1, Command::AddScene, Origin::Gui)?;
    let valid = vec![chapter("ch", &["a", "b"])];
    let ids = vec!["a".to_owned(), "b".to_owned()];
    assert!(StoryOutline::bind(&store, &scope(), &empty, vec![], vec![]).is_err());
    for bad in [vec!["a".into()], vec!["a".into(), "a".into()], vec!["a".into(), "../b".into()]] {
        assert!(StoryOutline::bind(&store, &scope(), &now, bad, valid.clone()).is_err());
    }
    let mut outline = StoryOutline::bind(&store, &scope(), &now, ids.clone(), valid.clone())?;
    for bad in [
        vec![chapter("ch", &["a"])],
        vec![chapter("ch", &["b", "b"])],
        vec![chapter("ch", &["b", "other"])],
        vec![chapter("ch", &["a"]), chapter("ch", &["b"])],
        vec![chapter("ch", &[]), chapter("other", &["a", "b"])],
        vec![chapter("../ch", &["a", "b"])],
        vec![Chapter { title: " ".into(), ..chapter("ch", &["a", "b"]) }],
        vec![Chapter { title: "x\nx".into(), ..chapter("ch", &["a", "b"]) }],
        vec![Chapter { title: "x".repeat(513), ..chapter("ch", &["a", "b"]) }],
    ] {
        assert!(outline.regroup(&scope(), bad).is_err());
        assert_eq!(outline.view(&scope())?.chapters, valid);
    }
    let illustration = ProjectScope::new(ProjectKind::Illustration, "paper", "rough")?;
    assert!(StoryOutline::bind(&store, &illustration, &now, ids, valid.clone()).is_err());
    for other in [
        ProjectScope::new(ProjectKind::Comic, "other", "rough")?,
        ProjectScope::new(ProjectKind::Comic, "paper", "other")?,
        illustration,
    ] {
        assert!(matches!(outline.view(&other), Err(e) if e.kind() == ErrorKind::PermissionDenied));
        assert!(outline.regroup(&other, valid.clone()).is_err());
    }
    assert_eq!(store.snapshot()?.version, now.version);
    Ok(())
}
