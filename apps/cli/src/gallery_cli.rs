use anyhow::{Context, Result, bail, ensure};
use huige_core::gallery::{Gallery, GalleryKind};
use huige_core::image_parameters::NovelAiImageParameters;
use std::{ffi::OsString, path::Path};

pub fn run(mut args: impl Iterator<Item = OsString>) -> Result<()> {
    let usage = "用法: huige gallery list <materials|outputs> | import <image> | save-output <image> | settings <image.png> | provenance <image.png>";
    let action = args.next().context(usage)?;
    let value = args.next().context(usage)?;
    ensure!(args.next().is_none(), "{usage}");
    if action == "provenance" {
        let inspection = NovelAiImageParameters::inspect_png(Path::new(&value));
        println!("{}", serde_json::to_string(&inspection.provenance)?);
        return Ok(());
    }
    if action == "settings" {
        println!(
            "{}",
            serde_json::to_string(&NovelAiImageParameters::read_png(Path::new(&value)))?
        );
        return Ok(());
    }
    let gallery = Gallery::local()?;
    if action == "list" {
        let kind = match value.to_str() {
            Some("materials") => GalleryKind::Material,
            Some("outputs") => GalleryKind::Output,
            _ => bail!("{usage}"),
        };
        println!("{}", serde_json::to_string(&gallery.list(kind)?)?);
    } else {
        let kind = match action.to_str() {
            Some("import") => GalleryKind::Material,
            Some("save-output") => GalleryKind::Output,
            _ => bail!("{usage}"),
        };
        println!(
            "{}",
            serde_json::to_string(&gallery.import(kind, Path::new(&value))?)?
        );
    }
    Ok(())
}
