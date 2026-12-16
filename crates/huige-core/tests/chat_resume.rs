use huige_core::{
    creation_journal::{
        self, Transcript,
        thread::{Item, resume_thread, threads},
    },
    storage::LocalStore,
};
use std::{fs, io, path::PathBuf};

fn path(store: &LocalStore) -> PathBuf {
    store.root().join("agent/creation-session.sqlite")
}

fn fixture() -> io::Result<(tempfile::TempDir, LocalStore)> {
    let tmp = tempfile::tempdir()?;
    let store = LocalStore::initialize(tmp.path())?;
    Ok((tmp, store))
}

#[test]
fn reopen_an_incomplete_thread_in_another_process() -> io::Result<()> {
    const CHILD: &str = "HUIGE_CHAT_RESUME_TEST_CHILD";
    if std::env::var_os(CHILD).is_some() {
        let root = std::env::current_dir()?;
        assert!(root.join("agent/creation-session.sqlite").is_file());
        let store = LocalStore::initialize(root)?;
        assert_eq!(threads(&store)?, [2, 1]);
        let thread = resume_thread(&store, 1)?.unwrap();
        assert_eq!(thread.id, 1);
        assert_eq!(thread.omitted_lines, 0);
        assert!(matches!(&thread.leading[..],
            [Item::Unattributed(t), Item::Assistant(a)] if t == "旧记录" && a == "前文已滚出"
        ));
        assert_eq!(thread.turns.len(), 3);
        assert!(matches!(&thread.turns[0].items[..],
            [Item::User(q), Item::Activity(a), Item::Activity(b), Item::Assistant(r)]
                if q == "问题\n绘格 · 不是回复" && a == "读取中" && a == b && r == "答 · 案"
        ));
        assert!(matches!(&thread.turns[1].items[..], [Item::User(t)] if t == "第一条未回复"));
        assert!(matches!(&thread.turns[2].items[..],
            [Item::User(t), Item::Activity(a)] if t == "下一问" && a == "准备中"
        ));
        return Ok(());
    }
    let (_tmp, store) = fixture()?;
    let db = path(&store);
    let mut transcript = Transcript {
        lines: [
            "旧记录",
            "绘格 · 前文已滚出",
            "你 · 问题\n绘格 · 不是回复",
            "进度 · 读取中",
            "进度 · 读取中",
            "绘格 · 答 · 案",
            "你 · 第一条未回复",
        ]
        .map(String::from)
        .to_vec(),
    };
    let id = creation_journal::save_chat(&db, None, &transcript)?;
    creation_journal::save_chat(&db, None, &Transcript { lines: vec!["你 · 另一个会话".into()] })?;
    assert_eq!(resume_thread(&store, id)?.unwrap().turns.len(), 2);
    transcript.lines.extend(["你 · 下一问".to_owned(), "进度 · 准备中".to_owned()]);
    assert_eq!(creation_journal::save_chat(&db, Some(id), &transcript)?, id);
    let before = fs::read(&db)?;
    let output = std::process::Command::new(std::env::current_exe()?)
        .args(["--exact", "reopen_an_incomplete_thread_in_another_process"])
        .env(CHILD, "1")
        .current_dir(store.root())
        .output()?;
    assert!(output.status.success(), "{output:?}");
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
    assert_eq!(fs::read(&db)?, before);
    assert_eq!(creation_journal::chats(&db)?[1].lines, transcript.lines);
    Ok(())
}

#[test]
fn missing_legacy_and_evicted_threads_never_fall_back_or_write() -> io::Result<()> {
    let (_tmp, store) = fixture()?;
    let db = path(&store);
    assert!(threads(&store)?.is_empty());
    assert!(resume_thread(&store, 1)?.is_none());
    assert!(!db.exists());
    creation_journal::append(&db, "旧任务")?;
    let old = fs::read(&db)?;
    assert!(threads(&store)?.is_empty());
    assert!(resume_thread(&store, 1)?.is_none());
    assert_eq!(fs::read(&db)?, old);
    for _ in 0..21 {
        creation_journal::save_chat(&db, None, &Transcript::default())?;
    }
    assert_eq!(threads(&store)?, (2..=21).rev().collect::<Vec<_>>());
    assert!(resume_thread(&store, 1)?.is_none());
    assert!(resume_thread(&store, 0).is_err());
    assert!(resume_thread(&store, 21)?.unwrap().turns.is_empty());
    assert_eq!(creation_journal::load(&db)?, ["旧任务"]);
    Ok(())
}

#[test]
fn bounded_tail_keeps_order_without_fabricating_a_user_or_truncating_storage() -> io::Result<()> {
    let (_tmp, store) = fixture()?;
    let db = path(&store);
    let mut transcript = Transcript { lines: vec!["你 · 旧问题".into()] };
    transcript.lines.extend((0..81).map(|index| format!("进度 · {index}")));
    let id = creation_journal::save_chat(&db, None, &transcript)?;
    let recovered = resume_thread(&store, id)?.unwrap();
    assert_eq!(recovered.omitted_lines, 2);
    assert!(recovered.turns.is_empty());
    assert_eq!(recovered.leading.len(), 80);
    for (i, item) in recovered.leading.iter().enumerate() {
        assert!(matches!(item, Item::Activity(t) if t == &(i + 1).to_string()));
    }
    assert_eq!(creation_journal::chats(&db)?[0].lines, transcript.lines);
    Ok(())
}

#[test]
fn reject_bad_rows_without_leaking_contents_or_reading_neighbours() -> io::Result<()> {
    let (_tmp, store) = fixture()?;
    let db = path(&store);
    creation_journal::save_chat(&db, None, &Transcript { lines: vec!["你 · 保留".into()] })?;
    let connection = rusqlite::Connection::open(&db).map_err(io::Error::other)?;
    for data in [
        r#"{"lines":["PRIVATE""#,
        r#"{"lines":[{"PRIVATE":true}]}"#,
        r#"{"lines":[],"PRIVATE":2}"#,
        r#"{"lines":["PRIVATE"],"lines":[]}"#,
        r#"{"lines":["PRIVATE"],"schema":2}"#,
        r#"[["PRIVATE"]]"#,
    ] {
        connection.execute("INSERT INTO chats(transcript) VALUES (?1)", [data]).map_err(io::Error::other)?;
    }
    connection.execute(
        "INSERT INTO chats(transcript) VALUES (json_object('lines',json_array(printf('%*s',10485761,'x'))))",
        [],
    ).map_err(io::Error::other)?;
    let before = fs::read(&db)?;
    assert_eq!(threads(&store)?, [8, 7, 6, 5, 4, 3, 2, 1]);
    assert_eq!(resume_thread(&store, 1)?.unwrap().turns.len(), 1);
    for id in 2..=8 {
        let err = resume_thread(&store, id).err().unwrap();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(!err.to_string().contains("PRIVATE"));
    }
    assert_eq!(fs::read(&db)?, before);
    connection.execute("ALTER TABLE chats ADD COLUMN project_id INTEGER", []).map_err(io::Error::other)?;
    let future = fs::read(&db)?;
    assert!(threads(&store).is_err());
    assert!(resume_thread(&store, 1).is_err());
    assert_eq!(fs::read(&db)?, future);
    Ok(())
}
