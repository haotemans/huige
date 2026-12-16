use huige_core::{
    gallery::{
        Gallery, GalleryKind,
        mount::{Availability::*, DirectoryMount},
    },
    project::{ProjectKind, ProjectScope},
};
use std::{collections::HashSet, fs, io, path::Path};

#[test]
fn managed_original_lookup_survives_relocation_and_ignores_thumbnail_and_duplicates()
-> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("data");
    let gallery = Gallery::new(root.clone());
    let mut allowed = HashSet::new();
    for ext in ["png", "jpg", "webp"] {
        let source = tmp.path().join(format!("同名.{ext}"));
        image::RgbImage::new(2, 3).save(&source).unwrap();
        for kind in [
            GalleryKind::Material,
            GalleryKind::Output,
            GalleryKind::Output,
        ] {
            let item = gallery.import(kind, &source).unwrap();
            let id = gallery.managed_id(&item)?;
            assert!(allowed.insert(id.clone()));
            assert!(id.ends_with(ext));
            assert_eq!(gallery.managed_status(&id)?, Present);
            assert!(
                Gallery::new(tmp.path().join("other"))
                    .managed_id(&item)
                    .is_err()
            );
            // A missing preview must not hide an intact original or cause re-import.
            fs::rename(&item.thumbnail, item.thumbnail.with_extension("offline"))?;
            assert_eq!(gallery.managed_status(&id)?, Present);
            assert!(!item.thumbnail.exists());
            assert_eq!(fs::read(&item.original)?, fs::read(&source)?);
        }
    }
    assert_eq!(allowed.len(), 9);
    let target = tmp.path().join("moved");
    fs::rename(&root, &target)?;
    let reopened = Gallery::new(target);
    for id in &allowed {
        assert_eq!(gallery.managed_status(id)?, RootUnavailable);
        assert_eq!(reopened.managed_status(id)?, Present);
    }
    let id = allowed.iter().next().unwrap();
    let manifest = serde_json::json!({
        "version":1, "project_id":"p", "kind":"illustration",
        "sessions":[{"session_id":"s","asset_ids":[id,id]}]
    })
    .to_string();
    let scope = ProjectScope::new(ProjectKind::Illustration, "p", "s")?;
    assert_eq!(
        scope.session_assets(manifest.as_bytes(), &allowed)?,
        [id.as_str(), id.as_str()]
    );
    assert!(
        scope
            .session_assets(manifest.as_bytes(), &HashSet::new())
            .is_err()
    );
    assert!(!root.exists());
    Ok(())
}

#[test]
fn mounted_entries_survive_unplug_and_replug_without_disk_writes() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("external");
    let parked = tmp.path().join("disconnected");
    let mut mount = DirectoryMount::selected(&root)?;
    let mut other = DirectoryMount::selected(tmp.path())?;
    let id = "ref_007";
    let filename = "参考图/原件.PNG";
    mount.index(id, filename)?;
    mount.index(id, filename)?;
    mount.index("ref_008", filename)?;
    other.index(id, "unrelated.jpeg")?;
    assert_eq!(mount.status("unknown"), None);
    assert_eq!(mount.status(id), Some(RootUnavailable));
    assert!(!root.exists());
    fs::create_dir_all(root.join("参考图"))?;
    assert_eq!(mount.status(id), Some(Missing));
    // Metadata only. Not a promise that the contents are a valid PNG.
    fs::write(root.join(filename), b"synthetic")?;
    assert_eq!(mount.status(id), Some(Present));
    assert_eq!(other.status(id), Some(Missing));
    assert_eq!(
        mount.index(id, "other.jpg").unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );
    fs::rename(&root, &parked)?;
    assert_eq!(mount.status(id), Some(RootUnavailable));
    assert!(!root.exists());
    fs::rename(&parked, &root)?;
    assert_eq!(mount.status(id), Some(Present));
    assert_eq!(mount.status("ref_008"), Some(Present));
    assert_eq!(fs::read_dir(&root)?.count(), 1);
    assert_eq!(fs::read_dir(root.join("参考图"))?.count(), 1);
    assert_eq!(fs::read(root.join(filename))?, b"synthetic");
    Ok(())
}

#[test]
fn invalid_names_and_large_indexes_are_bounded() -> io::Result<()> {
    let tmp = tempfile::tempdir()?;
    assert!(DirectoryMount::selected(Path::new("relative")).is_err());
    assert!(DirectoryMount::selected(&tmp.path().join("child/..")).is_err());
    let mut mount = DirectoryMount::selected(tmp.path())?;
    for rel in [
        "",
        "/foo.png",
        "//server/share/test.png",
        r"C:\foo.png",
        "C:foo.png",
        "../a.png",
        "a/../../b.png",
        "x/./y.png",
        "x//y.png",
        "x/.. /a.png",
        "x./a.png",
        "x.png/",
        "x.png:stream.jpg",
        "x/CON.PNG",
        "nul ./file.jpg",
        "Lpt².jpeg",
        "COnOut$.png",
        "com8.png",
        "x\0y.png",
        "x\ty.png",
        "unsupported.bmp",
        &format!("{}x.png", "a/".repeat(32)),
        &format!("{}.jpg", "z".repeat(252)),
        &format!("{}x.png", format!("{}/", "a".repeat(128)).repeat(8)),
    ] {
        assert_eq!(
            mount.index("ref", rel).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }
    for id in ["", "x/y", "x.y", "_first", &"x".repeat(129)] {
        assert!(mount.index(id, "ok.png").is_err());
    }
    assert_eq!(mount.status("ref"), None);
    for n in 0..8192 {
        mount.index(&format!("r{n}"), "ok.png")?;
    }
    mount.index("r0", "ok.png")?;
    assert!(mount.index("full", "ok.png").is_err());
    assert_eq!(mount.status("r8191"), Some(Missing));
    let gallery = Gallery::new(tmp.path().join("data"));
    for id in [
        "outputs-image-abcdef-png/other",
        "outputs-image-../xyz-png",
        "outputs-image-abcdef-png:stream",
        "materials-image-abc-jpg",
        "outputs-image-abcdef-PNG",
        "outputs-image-123456-bmp",
        "other-image-abcdef-png",
    ] {
        assert_eq!(
            gallery.managed_status(id).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn links_at_every_depth_and_nonfiles_are_blocked() -> io::Result<()> {
    use std::os::unix::fs::symlink;
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("selected");
    let other = tmp.path().join("not-selected");
    fs::create_dir(&root)?;
    fs::create_dir_all(other.join("sub"))?;
    fs::write(other.join("sub/a.png"), b"off limits")?;
    symlink(&other, root.join("linked"))?;
    symlink(other.join("sub/a.png"), root.join("alias.png"))?;
    fs::create_dir(root.join("directory.png"))?;
    let mut mount = DirectoryMount::selected(&root)?;
    for (id, rel) in [
        ("child", "linked/sub/a.png"),
        ("leaf", "alias.png"),
        ("dir", "directory.png"),
    ] {
        mount.index(id, rel)?;
        assert_eq!(mount.status(id), Some(Blocked));
    }
    for suffix in ["linked", "linked/", "linked/.", "linked/sub"] {
        let mut mount = DirectoryMount::selected(&root.join(suffix))?;
        mount.index(
            "ref",
            if suffix.ends_with("sub") {
                "a.png"
            } else {
                "sub/a.png"
            },
        )?;
        assert_eq!(mount.status("ref"), Some(Blocked), "bad root {suffix}");
    }
    let gallery = Gallery::new(root.clone());
    fs::create_dir_all(root.join("assets/gallery/outputs"))?;
    symlink(&other, root.join("assets/gallery/outputs/image-abc123"))?;
    assert_eq!(gallery.managed_status("outputs-image-abc123-png")?, Blocked);
    assert_eq!(fs::read(other.join("sub/a.png"))?, b"off limits");
    Ok(())
}
