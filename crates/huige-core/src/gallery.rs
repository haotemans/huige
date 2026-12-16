pub mod mount;

use std::{
    fmt, fs, io,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use image::{ImageFormat, ImageReader};
use serde::{Deserialize, Serialize};

use crate::storage::LocalStore;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GalleryKind {
    #[default]
    Material,
    Output,
}

impl GalleryKind {
    fn directory(self) -> &'static str {
        match self {
            Self::Material => "materials",
            Self::Output => "outputs",
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Format {
    Png,
    Jpeg,
    Webp,
}

impl Format {
    fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Webp => "webp",
        }
    }
}

#[derive(Debug, Deserialize, Serialize)]
struct Metadata {
    name: String,
    width: u32,
    height: u32,
    imported_ms: u64,
    format: Format,
}

#[derive(Clone, Debug, Serialize)]
pub struct GalleryItem {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub imported_ms: u64,
    pub original: PathBuf,
    pub thumbnail: PathBuf,
}

#[derive(Default, Serialize)]
pub struct GalleryListing {
    pub items: Vec<GalleryItem>,
    pub skipped: usize,
}

#[derive(Debug)]
pub enum GalleryError {
    Io(io::Error),
    Image(image::ImageError),
    Json(serde_json::Error),
    Unsupported,
}

impl fmt::Display for GalleryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => error.fmt(f),
            Self::Image(error) => error.fmt(f),
            Self::Json(error) => error.fmt(f),
            Self::Unsupported => f.write_str("图库支持 PNG、JPEG 和 WebP"),
        }
    }
}

impl std::error::Error for GalleryError {}
impl From<io::Error> for GalleryError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}
impl From<image::ImageError> for GalleryError {
    fn from(error: image::ImageError) -> Self {
        Self::Image(error)
    }
}
impl From<serde_json::Error> for GalleryError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

pub struct Gallery {
    root: PathBuf,
}

impl Gallery {
    pub fn local() -> Result<Self, GalleryError> {
        let root = LocalStore::default_root()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "找不到绘格本地数据目录"))?;
        Ok(Self::new(root))
    }

    pub fn new(data_root: PathBuf) -> Self {
        Self {
            root: data_root.join("assets/gallery"),
        }
    }

    pub fn import(&self, kind: GalleryKind, source: &Path) -> Result<GalleryItem, GalleryError> {
        if !source.is_file() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "请选择图片文件").into());
        }
        let directory = self.root.join(kind.directory());
        fs::create_dir_all(&directory)?;
        let staging = tempfile::Builder::new()
            .prefix(".pending-")
            .tempdir_in(&directory)?;
        let copied = staging.path().join("incoming");
        fs::copy(source, &copied)?;
        let reader = ImageReader::open(&copied)?.with_guessed_format()?;
        let format = match reader.format() {
            Some(ImageFormat::Png) => Format::Png,
            Some(ImageFormat::Jpeg) => Format::Jpeg,
            Some(ImageFormat::WebP) => Format::Webp,
            _ => return Err(GalleryError::Unsupported),
        };
        let image = reader.decode()?;
        image
            .thumbnail(320, 320)
            .save_with_format(staging.path().join("preview.png"), ImageFormat::Png)?;
        let metadata = Metadata {
            name: source
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            width: image.width(),
            height: image.height(),
            imported_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64,
            format,
        };
        fs::rename(copied, original_path(staging.path(), format))?;
        serde_json::to_writer(
            fs::File::create(staging.path().join("entry.json"))?,
            &metadata,
        )?;
        let suffix = staging
            .path()
            .file_name()
            .expect("staged directory has a name")
            .to_string_lossy();
        let committed = directory.join(format!("image-{}", suffix.trim_start_matches(".pending-")));
        fs::rename(staging.path(), &committed)?;
        Ok(item(&committed, metadata))
    }

    /// Record an explicit selection in the illustration workspace.
    pub fn record_opened(&self, item: &GalleryItem) -> Result<(), GalleryError> {
        let directory = item.original.parent().filter(|directory| {
            [GalleryKind::Material, GalleryKind::Output]
                .into_iter()
                .any(|kind| directory.parent() == Some(self.root.join(kind.directory()).as_path()))
                && directory
                    .file_name()
                    .is_some_and(|name| name.to_string_lossy().starts_with("image-"))
        });
        let Some(directory) = directory else {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "图片不属于当前图库").into());
        };
        if !item.original.is_file() {
            return Err(io::Error::new(io::ErrorKind::NotFound, "找不到图库原图").into());
        }
        fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(directory.join("last-opened"))?
            .set_modified(SystemTime::now())?;
        Ok(())
    }

    /// The newest saved outputs and explicitly opened images, ordered oldest to newest.
    pub fn recent(&self, limit: usize) -> Result<Vec<GalleryItem>, GalleryError> {
        let mut recent = Vec::new();
        for kind in [GalleryKind::Material, GalleryKind::Output] {
            for item in self.list(kind)?.items {
                let opened = item
                    .original
                    .parent()
                    .and_then(|directory| fs::metadata(directory.join("last-opened")).ok())
                    .and_then(|metadata| metadata.modified().ok())
                    .and_then(|modified| modified.duration_since(UNIX_EPOCH).ok())
                    .map(|elapsed| elapsed.as_millis() as u64);
                let time = match (kind, opened) {
                    (GalleryKind::Material, Some(time)) => time,
                    (GalleryKind::Material, None) => continue,
                    (GalleryKind::Output, time) => time.unwrap_or_default().max(item.imported_ms),
                };
                recent.push((time, item));
            }
        }
        recent.sort_unstable_by(|(a, first), (b, second)| {
            b.cmp(a).then_with(|| first.original.cmp(&second.original))
        });
        recent.truncate(limit);
        Ok(recent.into_iter().rev().map(|(_, item)| item).collect())
    }

    pub fn list(&self, kind: GalleryKind) -> Result<GalleryListing, GalleryError> {
        let directory = self.root.join(kind.directory());
        let mut listing = GalleryListing::default();
        let entries = match fs::read_dir(directory) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(listing),
            Err(error) => return Err(error.into()),
        };
        for entry in entries {
            let entry = entry?;
            if !entry.file_type()?.is_dir()
                || !entry.file_name().to_string_lossy().starts_with("image-")
            {
                continue;
            }
            match read_item(&entry.path()) {
                Ok(item) => listing.items.push(item),
                Err(_) => listing.skipped += 1,
            }
        }
        listing.items.sort_by(|a, b| {
            b.imported_ms
                .cmp(&a.imported_ms)
                .then_with(|| a.original.cmp(&b.original))
        });
        Ok(listing)
    }
}

fn original_path(directory: &Path, format: Format) -> PathBuf {
    directory.join(format!("image.{}", format.extension()))
}

fn item(directory: &Path, metadata: Metadata) -> GalleryItem {
    GalleryItem {
        name: metadata.name,
        width: metadata.width,
        height: metadata.height,
        imported_ms: metadata.imported_ms,
        original: original_path(directory, metadata.format),
        thumbnail: directory.join("preview.png"),
    }
}

fn read_item(directory: &Path) -> Result<GalleryItem, GalleryError> {
    let metadata = serde_json::from_reader(fs::File::open(directory.join("entry.json"))?)?;
    let item = item(directory, metadata);
    if !item.original.is_file() || !item.thumbnail.is_file() {
        return Err(io::Error::new(io::ErrorKind::NotFound, "图库条目缺少原图或缩略图").into());
    }
    Ok(item)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_keeps_opened_materials_and_saved_outputs_across_restarts() {
        let folder = tempfile::tempdir().unwrap();
        let source = folder.path().join("sample.png");
        image::RgbImage::new(24, 16).save(&source).unwrap();
        let root = folder.path().join("local");
        let gallery = Gallery::new(root.clone());
        let material = gallery.import(GalleryKind::Material, &source).unwrap();
        let unopened = gallery.import(GalleryKind::Material, &source).unwrap();
        let output = gallery.import(GalleryKind::Output, &source).unwrap();
        assert_eq!(gallery.recent(4).unwrap()[0].original, output.original);
        gallery.record_opened(&material).unwrap();

        // Give the material a deterministic earlier position than the new output.
        fs::OpenOptions::new()
            .write(true)
            .open(material.original.parent().unwrap().join("last-opened"))
            .unwrap()
            .set_modified(UNIX_EPOCH + std::time::Duration::from_secs(10))
            .unwrap();
        let reopened = Gallery::new(root);
        let recent = reopened.recent(4).unwrap();
        assert_eq!(recent.len(), 2);
        assert_eq!(recent[0].original, material.original);
        assert_eq!(recent[1].original, output.original);
        assert!(recent.iter().all(|item| item.original != unopened.original));
        assert_eq!(reopened.recent(1).unwrap()[0].original, output.original);
    }

    #[test]
    fn retains_local_copies_and_distinguishes_materials_from_outputs() {
        let folder = tempfile::tempdir().unwrap();
        let source = folder.path().join("same-name.png");
        image::RgbImage::new(400, 300).save(&source).unwrap();
        let original = fs::read(&source).unwrap();
        let root = folder.path().join("local");
        let gallery = Gallery::new(root.clone());
        let first = gallery.import(GalleryKind::Material, &source).unwrap();
        let second = gallery.import(GalleryKind::Material, &source).unwrap();
        let output = gallery.import(GalleryKind::Output, &source).unwrap();
        fs::remove_file(source).unwrap();
        let reopened = Gallery::new(root);
        assert_eq!(reopened.list(GalleryKind::Material).unwrap().items.len(), 2);
        assert_eq!(
            reopened.list(GalleryKind::Output).unwrap().items[0].name,
            "same-name.png"
        );
        assert_ne!(first.original, second.original);
        assert_eq!(fs::read(output.original).unwrap(), original);
        let preview = image::open(first.thumbnail).unwrap();
        assert_eq!((preview.width(), preview.height()), (320, 240));
    }

    #[test]
    fn invalid_import_does_not_create_a_gallery_item() {
        let folder = tempfile::tempdir().unwrap();
        let broken = folder.path().join("broken.png");
        fs::write(&broken, b"not an image").unwrap();
        let gallery = Gallery::new(folder.path().join("local"));
        assert!(gallery.import(GalleryKind::Material, &broken).is_err());
        let listing = gallery.list(GalleryKind::Material).unwrap();
        assert!(listing.items.is_empty());
        assert_eq!(listing.skipped, 0);
    }
}
