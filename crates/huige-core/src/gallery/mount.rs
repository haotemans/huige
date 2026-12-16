//! Trusted-host, read-only presence queries. Never treat a status as permission
//! to open a path: no handle is retained and the filesystem may change.
use super::{Format, Gallery, GalleryItem, GalleryKind, original_path};
use crate::project::valid_id;
use serde::Serialize;
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Component, Path, PathBuf},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Availability {
    /// A regular file exists. No bytes were opened, hashed or decoded.
    Present,
    /// A directory in the selected root itself is absent; retain the index.
    RootUnavailable,
    /// The root exists, but this entry does not. This is not a tombstone.
    Missing,
    /// Link, reparse point, special file or unexpected object type.
    Blocked,
    /// Other I/O error; nothing can be inferred about deletion.
    Inaccessible,
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "图库标识、目录或相对文件名无效",
    )
}

fn validate_root(root: &Path) -> io::Result<()> {
    if !root.is_absolute()
        || root.as_os_str().len() > 4096
        || root.components().count() > 64
        || root
            .components()
            .any(|c| matches!(c, Component::ParentDir | Component::CurDir))
    {
        return Err(invalid());
    }
    #[cfg(windows)]
    {
        use std::path::Prefix;
        if !matches!(root.components().next(), Some(Component::Prefix(p))
            if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
        {
            return Err(invalid());
        }
    }
    Ok(())
}

// Inspect ancestors before children and never follow a final symlink. This is
// deliberately advisory; the result is not a race-free file-open primitive.
fn inspect(path: &Path, directory: bool, absent: Availability) -> Result<(), Availability> {
    let metadata = fs::symlink_metadata(path).map_err(|err| match err.kind() {
        io::ErrorKind::NotFound => absent,
        _ => Availability::Inaccessible,
    })?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // FILE_ATTRIBUTE_REPARSE_POINT also covers junctions.
        if metadata.file_attributes() & 0x400 != 0 {
            return Err(Availability::Blocked);
        }
    }
    if (directory && !metadata.is_dir()) || (!directory && !metadata.is_file()) {
        return Err(Availability::Blocked);
    }
    Ok(())
}

fn probe(root: &Path, relative: &Path) -> Availability {
    let ancestors: Vec<_> = root.ancestors().filter(|p| p.is_absolute()).collect();
    for directory in ancestors.into_iter().rev() {
        if let Err(state) = inspect(directory, true, Availability::RootUnavailable) {
            return state;
        }
    }
    let mut path = root.to_path_buf();
    let mut components = relative.components().peekable();
    while let Some(part) = components.next() {
        let Component::Normal(name) = part else {
            return Availability::Blocked;
        };
        path.push(name);
        if let Err(state) = inspect(&path, components.peek().is_some(), Availability::Missing) {
            return state;
        }
    }
    Availability::Present
}

// Use one portable spelling on every host. Validate before Path::components
// can normalize an empty component, current-directory marker, or separator.
fn valid_part(part: &str) -> bool {
    if part.is_empty()
        || part.len() > 255
        || part.ends_with(['.', ' '])
        || part
            .chars()
            .any(|c| c.is_control() || r#"\:<>|"?*"#.contains(c))
    {
        return false;
    }
    let base = part
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end_matches(' ')
        .to_ascii_uppercase();
    !matches!(
        base.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) && !base
        .strip_prefix("COM")
        .or_else(|| base.strip_prefix("LPT"))
        .is_some_and(|n| {
            matches!(
                n,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
}

/// One explicitly selected directory, with a bounded host-supplied index.
/// Neither paths nor IDs from a project manifest grant access to this object.
pub struct DirectoryMount {
    root: PathBuf,
    entries: BTreeMap<String, PathBuf>,
}

impl DirectoryMount {
    /// A disconnected root can be selected again without recreating it.
    pub fn selected(root: &Path) -> io::Result<Self> {
        validate_root(root)?;
        Ok(Self {
            // A trailing slash (or "/.") would make e.g. lstat("link/")
            // inspect the directory *through* a symlink rather than the link.
            root: root.components().collect(),
            entries: BTreeMap::new(),
        })
    }

    /// Remember an existing reference in memory, not a copy of its contents.
    /// Replaying an ID with a different path never silently changes its target.
    pub fn index(&mut self, id: &str, relative: &str) -> io::Result<()> {
        if !valid_id(id)
            || relative.len() > 1024
            || relative.split('/').count() > 32
            || !relative.split('/').all(valid_part)
            || !Path::new(relative)
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|ext| {
                    matches!(
                        ext.to_ascii_lowercase().as_str(),
                        "jpg" | "jpeg" | "png" | "webp"
                    )
                })
        {
            return Err(invalid());
        }
        if let Some(path) = self.entries.get(id) {
            return if path == Path::new(relative) {
                Ok(())
            } else {
                Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "资产标识已指向其他条目",
                ))
            };
        }
        if self.entries.len() >= 8192 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "单个挂载索引已满",
            ));
        }
        self.entries.insert(id.into(), relative.into());
        Ok(())
    }

    /// None means the ID isn't indexed in this mount; no fallback lookup.
    pub fn status(&self, id: &str) -> Option<Availability> {
        let relative = self.entries.get(id)?;
        Some(probe(&self.root, relative))
    }
}

// Existing Gallery::import publishes "image-" plus tempfile's six alphanumeric
// characters. No display name, arbitrary project ID, or path is interpolated.
fn decode(id: &str) -> io::Result<(GalleryKind, &str, Format)> {
    if id.len() > 32 {
        return Err(invalid());
    }
    let (bucket, rest) = id.split_once('-').ok_or_else(invalid)?;
    let kind = [GalleryKind::Material, GalleryKind::Output]
        .into_iter()
        .find(|kind| kind.directory() == bucket)
        .ok_or_else(invalid)?;
    let (directory, extension) = rest.rsplit_once('-').ok_or_else(invalid)?;
    let suffix = directory.strip_prefix("image-").ok_or_else(invalid)?;
    if suffix.len() != 6 || !suffix.bytes().all(|c| c.is_ascii_alphanumeric()) {
        return Err(invalid());
    }
    let format = [Format::Png, Format::Jpeg, Format::Webp]
        .into_iter()
        .find(|f| f.extension() == extension)
        .ok_or_else(invalid)?;
    Ok((kind, directory, format))
}

impl Gallery {
    /// Derive a relocatable, gallery-scoped identity from a real imported
    /// original's layout, not from its thumbnail, name or byte content.
    pub fn managed_id(&self, item: &GalleryItem) -> io::Result<String> {
        let path = item
            .original
            .strip_prefix(&self.root)
            .map_err(|_| invalid())?;
        if path.as_os_str().len() > 64 {
            return Err(invalid());
        }
        let mut parts = path.iter().map_while(|s| s.to_str());
        let bucket = parts.next().ok_or_else(invalid)?;
        let directory = parts.next().ok_or_else(invalid)?;
        let extension = parts
            .next()
            .and_then(|n| n.strip_prefix("image."))
            .ok_or_else(invalid)?;
        let id = format!("{bucket}-{directory}-{extension}");
        let (kind, folder, format) = decode(&id)?;
        if path != original_path(&Path::new(kind.directory()).join(folder), format) {
            return Err(invalid());
        }
        Ok(id)
    }

    /// Probe a single previously indexed original. Does not rescan the gallery
    /// or require an intact thumbnail; it cannot repair the image or metadata.
    pub fn managed_status(&self, id: &str) -> io::Result<Availability> {
        validate_root(&self.root)?;
        let (kind, folder, format) = decode(id)?;
        let path = original_path(&Path::new(kind.directory()).join(folder), format);
        Ok(probe(&self.root, &path))
    }
}
