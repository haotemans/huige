use huige_core::{
    storyboard::Storyboard,
    sync::{Command::*, Origin::*, Selection, Store},
};
use std::{
    io::Result,
    sync::{Arc, Barrier},
};

#[test]
fn resume_after_gui_edit_and_agent_undo() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("storyboard.sqlite");
    let mut gui = Store::open(&path)?;
    let mut agent = Store::open(&path)?;
    assert!(agent.snapshot()?.selected().is_none());
    let selection = Select {
        selected: Some(Selection {
            scene: None,
            panel: 2,
        }),
    };
    gui.apply(0, selection.clone(), Gui)?;
    assert_eq!(gui.apply(1, selection, Gui)?.version, 1);
    let before = agent.snapshot()?.selected().unwrap();
    agent.apply(
        1,
        Dialogue {
            panel: 2,
            text: "到站了".into(),
        },
        Agent,
    )?;
    assert!(gui.changed(1)?);
    assert_eq!(gui.snapshot()?.selected().unwrap().1.text, "到站了");
    drop(agent);
    let mut resumed = Store::open(&path)?;
    let events = resumed.events(1)?;
    assert_eq!(events.len(), 1);
    assert!(matches!(events[0].origin, Agent));
    assert!(gui.apply(1, Undo, Gui).is_err());
    let restored = resumed.apply(2, Undo, Cli)?.selected().unwrap();
    assert_eq!(restored.1.text, before.1.text);
    assert_eq!(restored.1.revision, 2);
    assert_eq!(gui.events(2)?[0].undo_of, Some(2));
    assert!(gui.apply(3, Undo, Gui).is_err());
    assert!(gui.events(3)?.is_empty());
    Ok(())
}

#[test]
fn simultaneous_prompt_writers_and_rollback() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("storyboard.sqlite");
    let mut reader = Store::open(&path)?;
    let initial = reader.snapshot()?.text;
    let gate = Arc::new(Barrier::new(2));
    let workers = [Gui, Cli].map(|origin| {
        let mut db = Store::open(&path).unwrap();
        let gate = gate.clone();
        std::thread::spawn(move || {
            gate.wait();
            db.apply(
                0,
                Prompt {
                    positive: format!("{origin:?}"),
                    negative: "blur".into(),
                },
                origin,
            )
        })
    });
    let results = workers.map(|t| t.join().unwrap());
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    assert!(results.iter().any(|r| {
        r.as_ref()
            .is_err_and(|e| e.to_string().contains("版本冲突"))
    }));
    assert_eq!(reader.events(0)?.len(), 1);
    assert_eq!(reader.snapshot()?.text.negative, "blur");
    assert_eq!(reader.apply(1, Undo, Cli)?.text, initial);
    rusqlite::Connection::open(&path)
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER fail BEFORE INSERT ON events BEGIN SELECT RAISE(ABORT,'fail'); END;",
        )
        .unwrap();
    assert!(reader.apply(2, AddScene, Gui).is_err());
    assert!(reader.snapshot()?.board.scenes().is_empty());
    assert!(reader.events(2)?.is_empty());
    Ok(())
}

#[test]
fn existing_board_and_selected_note_share_one_transaction() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("storyboard.sqlite");
    let mut board = Storyboard::default();
    board.add_scene()?;
    board.set_note(0, 0, "旧稿".into())?;
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE storyboard(id INTEGER PRIMARY KEY,payload TEXT NOT NULL)")
        .unwrap();
    db.execute(
        "INSERT INTO storyboard VALUES(1,?)",
        [serde_json::to_string(&board)?],
    )
    .unwrap();
    let mut cli = Store::open(&path)?;
    assert_eq!(cli.snapshot()?.board, board);
    assert!(
        cli.apply(
            0,
            Note {
                scene: 1,
                panel: 0,
                text: String::new()
            },
            Cli
        )
        .is_err()
    );
    assert!(
        cli.apply(
            0,
            Select {
                selected: Some(Selection {
                    scene: Some(2),
                    panel: 1
                })
            },
            Cli
        )
        .is_err()
    );
    cli.apply(
        0,
        Select {
            selected: Some(Selection {
                scene: Some(1),
                panel: 1,
            }),
        },
        Gui,
    )?;
    cli.apply(
        1,
        Note {
            scene: 1,
            panel: 1,
            text: "新稿".into(),
        },
        Cli,
    )?;
    assert_eq!(Storyboard::load(&path)?.scenes()[0].panels[0], "新稿");
    assert!(board.save(&path, &board).is_err());
    assert_eq!(
        cli.apply(2, Undo, Agent)?.selected().unwrap().1.text,
        "旧稿"
    );
    let mut next = board.clone();
    next.add_panel(0)?;
    next.save(&path, &board)?;
    assert_eq!(cli.events(3)?.len(), 1);
    assert_eq!(cli.apply(4, Undo, Cli)?.board, board);
    Ok(())
}

#[test]
fn targeted_undo_preserves_later_manual_write_and_survives_reopen() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("storyboard.sqlite");
    let mut agent = Store::open(&path)?;
    let mut gui = Store::open(&path)?;
    let target = agent
        .apply(
            0,
            Dialogue {
                panel: 2,
                text: "助手对白".into(),
            },
            Agent,
        )?
        .version;
    let manual = gui
        .apply(
            target,
            Prompt {
                positive: "我的草稿".into(),
                negative: "".into(),
            },
            Gui,
        )?
        .version;
    drop(agent);
    let mut resumed = Store::open(&path)?;
    assert!(
        resumed
            .apply(manual, UndoRevision { version: target }, Agent)
            .is_err()
    );
    let saved = gui.snapshot()?;
    assert_eq!(saved.text.positive, "我的草稿");
    assert_eq!(saved.text.dialogues.inspect(1).unwrap().text, "助手对白");
    assert!(gui.events(manual)?.is_empty());

    let cleared = gui
        .apply(manual, UndoRevision { version: manual }, Gui)?
        .version;
    let selected = gui
        .apply(
            cleared,
            Select {
                selected: Some(Selection {
                    scene: None,
                    panel: 2,
                }),
            },
            Gui,
        )?
        .version;
    assert!(
        resumed
            .apply(cleared, UndoRevision { version: target }, Agent)
            .is_err()
    );
    let undone = resumed.apply(selected, UndoRevision { version: target }, Agent)?;
    assert_eq!(
        undone.selected().unwrap().1.text,
        huige_core::sync::SAMPLE[1]
    );
    assert_eq!(undone.text.selected.unwrap().panel, 2);
    assert_eq!(gui.events(selected)?[0].undo_of, Some(target));
    assert!(
        resumed
            .apply(undone.version, UndoRevision { version: target }, Agent)
            .is_err()
    );
    assert!(gui.events(undone.version)?.is_empty());
    Ok(())
}

#[test]
fn story_note_target_is_unambiguous_between_scenes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("storyboard.sqlite");
    let mut store = Store::open(&path)?;
    let mut v = 0;
    for op in [
        AddScene,
        AddScene,
        Note {
            scene: 1,
            panel: 1,
            text: "第一幕备注".into(),
        },
        Note {
            scene: 2,
            panel: 1,
            text: "第二幕备注".into(),
        },
        Select {
            selected: Some(Selection {
                scene: Some(2),
                panel: 1,
            }),
        },
    ] {
        v = store.apply(v, op, Gui)?.version;
    }
    let snap = Store::open(&path)?.snapshot()?;
    let (scene, panel, note) = snap.selected_story_note().unwrap();
    let tool = huige_core::agent_tools::dispatch(
        serde_json::from_str(r#"{"name":"read_selected_panel","arguments":{}}"#)?,
        huige_core::agent_tools::ToolContext {
            catalog: None,
            selected: Some(huige_core::agent_tools::SelectedPanel::Story {
                scene,
                panel,
                note,
                version: snap.version,
            }),
        },
    )
    .map_err(std::io::Error::other)?;
    assert_eq!(
        serde_json::to_value(tool)?,
        serde_json::json!({
            "status": "story_panel", "scene": 2, "panel": 1, "note": "第二幕备注", "version": v
        })
    );
    assert!(store.events(v)?.is_empty());
    Ok(())
}
