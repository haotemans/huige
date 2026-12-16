use huige_core::{
    prompt_edit::{Field, Replacement, Selection},
    prompt_writer::PromptModel,
    sync::{Origin, PromptPatch, PromptSnapshot, Store},
    tags::{PromptFormat, Tag, TagCatalog, TagCategory, TagOperation, TagQuery, TagResponse},
};
use std::{
    io::{ErrorKind, Result},
    ops::Range,
};

fn lookup(name: &str, category: TagCategory) -> Tag {
    let dir = tempfile::tempdir().unwrap();
    let catalog = TagCatalog::with_bundled(&dir.path().join("absent.sqlite")).unwrap();
    let TagResponse::Tags(tags) = catalog
        .query(TagQuery {
            operation: TagOperation::Resolve,
            text: name,
            category: Some(category),
            limit: 1,
        })
        .unwrap()
    else {
        panic!("catalog did not resolve {name}")
    };
    tags.into_iter().next().unwrap()
}

fn selection(range: Range<usize>, expected: &str) -> Selection<'_> {
    Selection {
        version: 1,
        field: Field::Positive,
        range,
        expected,
        locks: &[],
    }
}

fn snapshot(positive: &str) -> PromptSnapshot {
    PromptSnapshot {
        positive: positive.into(),
        negative: "原文".into(),
        version: 1,
        undo_version: None,
    }
}

#[test]
fn weight_only_changes_the_selected_duplicate_and_undo_restores_exact_bytes() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("studio.sqlite");
    let mut gui = Store::open(&db)?;
    let mut agent = Store::open(&db)?;
    let token = "1.2::ask (askzy)::";
    let prefix = format!("  🖌️e\u{301}，{token} ,\r\n ");
    let start = prefix.encode_utf16().count();
    let end = start + token.len();
    let original = format!("{prefix}{token}，  未知原文 ");
    let saved = gui.patch_prompt(
        PromptPatch {
            expected_version: 0,
            positive: Some(original.clone()),
            negative: Some(token.into()),
        },
        Origin::Gui,
    )?;
    let artist = lookup("ask_(askzy)", TagCategory::Artist);
    let weight = |hundredths| Replacement::ArtistWeight {
        model: PromptModel::NovelAi,
        artist: &artist,
        hundredths,
    };
    let locks = [0..start, end..end + 3];
    let selected = Selection {
        locks: &locks,
        ..selection(start..end, token)
    };
    let same = selected.preview(&saved, weight(120))?;
    assert_eq!(agent.patch_prompt(same.patch, Origin::Agent)?, saved);
    let preview = selected.preview(&agent.prompt_snapshot()?, weight(85))?;
    assert_eq!(preview.before, start..end);
    assert_eq!(preview.after, start..end + 1);
    assert_eq!(preview.locks, [0..start, end + 1..end + 4]);
    assert!(preview.patch.negative.is_none());
    assert!(gui.prompt_changes(1)?.events.is_empty());
    let applied = agent.patch_prompt(preview.patch, Origin::Agent)?;
    assert_eq!(
        applied.positive,
        format!("{prefix}0.85::ask (askzy)::，  未知原文 ")
    );
    assert_eq!(applied.negative, token);
    let updates = gui.prompt_changes(1)?;
    assert_eq!(updates.events.len(), 1);
    assert_eq!(updates.snapshot, applied);
    assert_eq!(gui.undo_prompt(2, 2, Origin::Gui)?.positive, original);
    assert_eq!(agent.prompt_snapshot()?.negative, token);
    Ok(())
}

#[test]
fn never_reweight_shared_malformed_unrelated_or_locked_artists_or_anima() {
    let artist = lookup("ask_(askzy)", TagCategory::Artist);
    let weight = |model, hundredths| Replacement::ArtistWeight {
        model,
        artist: &artist,
        hundredths,
    };
    for prompt in [
        "1.2::ask (askzy), rain::",
        "1.2::ask (askzy)",
        "artist:mika pikazo",
        "1.2::ask (askzy)::",
    ] {
        let range = match prompt.find("ask") {
            Some(start) => start..start + "ask (askzy)".len(),
            None => 0..prompt.len(),
        };
        let selected = selection(range.clone(), &prompt[range]);
        assert!(
            selected
                .preview(&snapshot(prompt), weight(PromptModel::NovelAi, 60))
                .is_err()
        );
    }
    let token = "1.2::ask (askzy)::";
    let current = snapshot(token);
    let mut edit = selection(0..token.len(), token);
    assert_eq!(
        edit.preview(&current, weight(PromptModel::Anima, 120))
            .unwrap_err()
            .kind(),
        ErrorKind::Unsupported
    );
    for value in [0, 10_001] {
        assert!(
            edit.preview(&current, weight(PromptModel::NovelAi, value))
                .is_err()
        );
    }
    let locks = [0..4, 5..8];
    edit.locks = &locks;
    assert_eq!(
        edit.preview(&current, weight(PromptModel::NovelAi, 60))
            .unwrap_err()
            .kind(),
        ErrorKind::PermissionDenied
    );
}

#[test]
fn ranges_cannot_split_or_join_graphemes_or_insert_inside_a_lock() -> Result<()> {
    let current = snapshot("🎨e\u{301}👩‍🎨\r\n日");
    for point in [1, 3, 6, 7, 10, 13, usize::MAX] {
        let edit = selection(point..point, "");
        assert_eq!(
            edit.preview(&current, Replacement::Text("x"))
                .unwrap_err()
                .kind(),
            ErrorKind::InvalidInput
        );
    }
    assert_eq!(
        selection(4..9, "👩‍🎨")
            .preview(&current, Replacement::Text("画"))?
            .after,
        4..5
    );
    assert!(
        selection(2..4, "é")
            .preview(&current, Replacement::Text("x"))
            .is_err()
    );
    let reversed = Range { start: 4, end: 2 };
    assert!(
        selection(reversed, "")
            .preview(&current, Replacement::Text(""))
            .is_err()
    );
    for lock in [0..4, 2..2, 1..4, 0..usize::MAX] {
        let edit = Selection {
            locks: std::slice::from_ref(&lock),
            ..selection(2..2, "")
        };
        assert!(edit.preview(&current, Replacement::Text("x")).is_err());
    }
    let lock = 0..2;
    let edit = Selection {
        locks: std::slice::from_ref(&lock),
        ..selection(2..2, "")
    };
    assert!(
        edit.preview(&current, Replacement::Text("\u{301}"))
            .is_err()
    );
    assert!(
        selection(1..2, "x")
            .preview(&snapshot("\rx\n"), Replacement::Text(""))
            .is_err()
    );
    Ok(())
}

#[test]
fn negative_tag_from_chinese_lookup_and_explicit_clear_do_not_rebase() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut host = Store::open(&dir.path().join("test.sqlite"))?;
    let raw = "masterpiece, @mika pikazo and @.sin, 原样保留";
    let before = host.patch_prompt(
        PromptPatch {
            expected_version: 0,
            positive: Some(raw.into()),
            negative: Some("原文".into()),
        },
        Origin::Gui,
    )?;
    let select = Selection {
        field: Field::Negative,
        ..selection(0..2, "原文")
    };
    let tag = lookup("鱼眼镜头", TagCategory::General);
    let preview = select.preview(
        &before,
        Replacement::CatalogTag {
            tag: &tag,
            format: PromptFormat::Danbooru,
        },
    )?;
    let stale_clear = select.preview(&before, Replacement::Text(""))?;
    assert_eq!(
        serde_json::to_value(&stale_clear.patch)?,
        serde_json::json!({"expectedVersion":"1","negative":""})
    );
    let next = host.patch_prompt(preview.patch, Origin::Gui)?;
    assert_eq!(next.negative, "fisheye");
    assert_eq!(next.positive, raw);
    assert_eq!(
        host.patch_prompt(stale_clear.patch, Origin::Agent)
            .unwrap_err()
            .kind(),
        ErrorKind::WouldBlock
    );
    let updated = Selection {
        range: 0..7,
        expected: "fisheye",
        ..select
    };
    assert_eq!(
        updated
            .preview(&next, Replacement::Text(""))
            .unwrap_err()
            .kind(),
        ErrorKind::WouldBlock
    );
    assert!(host.prompt_changes(next.version)?.events.is_empty());
    let clear = Selection {
        version: next.version,
        ..updated
    }
    .preview(&next, Replacement::Text(""))?;
    let cleared = host.patch_prompt(clear.patch, Origin::Gui)?;
    assert!(cleared.negative.is_empty());
    assert_eq!(cleared.positive, raw);
    Ok(())
}

#[test]
fn a_numeric_suffix_that_cannot_round_trip_preserves_the_original_spelling() {
    let artist = lookup("kaigen_1025", TagCategory::Artist);
    let change = || Replacement::ArtistWeight {
        model: PromptModel::NovelAi,
        artist: &artist,
        hundredths: 120,
    };
    let current = snapshot("kaigen 1025, rain");
    assert!(
        selection(0..11, "kaigen 1025")
            .preview(&current, change())
            .is_err()
    );
    let explicit = snapshot("artist:kaigen_1025, rain");
    let preview = selection(0..18, "artist:kaigen_1025")
        .preview(&explicit, change())
        .unwrap();
    assert_eq!(
        preview.patch.positive.as_deref(),
        Some("1.20::artist:kaigen_1025::, rain")
    );
}

#[test]
fn literal_clothing_edit_rebases_only_the_following_lock() -> Result<()> {
    let prefix = "masterpiece, @mika pikazo and @.sin, ";
    let before = snapshot(&format!("{prefix}蓝色卫衣，格子裙  \n"));
    let start = prefix.len();
    let locks = [0..start, start + 5..start + 8];
    let edit = Selection {
        locks: &locks,
        ..selection(start..start + 4, "蓝色卫衣")
    };
    let preview = edit.preview(&before, Replacement::Text("白衫"))?;
    assert_eq!(preview.after, start..start + 2);
    assert_eq!(preview.locks, [0..start, start + 3..start + 6]);
    assert_eq!(
        preview.patch.positive,
        Some(format!("{prefix}白衫，格子裙  \n"))
    );
    assert!(preview.patch.negative.is_none());

    Ok(())
}

#[test]
fn explicit_numeric_artist_keeps_its_prefix() -> Result<()> {
    // The known catalog name can consist entirely of digits. An explicit artist
    // token is still unambiguous; never guess a different spelling.
    let artist = lookup("7010", TagCategory::Artist);
    let explicit = snapshot("artist:7010, rain");
    let preview = selection(0..11, "artist:7010").preview(
        &explicit,
        Replacement::ArtistWeight {
            model: PromptModel::NovelAi,
            artist: &artist,
            hundredths: 120,
        },
    )?;
    assert_eq!(
        preview.patch.positive.as_deref(),
        Some("1.20::artist:7010::, rain")
    );
    Ok(())
}
