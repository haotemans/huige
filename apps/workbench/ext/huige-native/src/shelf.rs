//! Read-only projections. Originals never enter the JS heap.
use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use huige_core::{
    artist_presets::{self, Version},
    gallery::{Gallery, GalleryKind},
};
use std::io::Read;

const PAGE: usize = 12;

#[derive(Debug, Clone, PartialEq, JsObject)]
pub struct Card {
    pub title: String,
    pub detail: String,
    pub thumbnail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, JsObject)]
pub struct Shelf {
    pub cards: Vec<Card>,
    pub more: bool,
    pub skipped: u32,
}

fn page(rows: impl Iterator<Item = Card>, offset: usize) -> Shelf {
    let mut rows = rows.skip(offset);
    let cards = rows.by_ref().take(PAGE).collect();
    Shelf {
        cards,
        more: rows.next().is_some(),
        skipped: 0,
    }
}

// Only serve the Core-managed thumbnail, never a path supplied by TSX or a
// filename from metadata. Refuse linked files and limit each response.
pub(super) fn thumbnail(path: &std::path::Path) -> Option<String> {
    if !path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    let mut data = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(512 * 1024 + 1)
        .read_to_end(&mut data)
        .ok()?;
    if data.len() > 512 * 1024 || !data.starts_with(b"\x89PNG\r\n\x1a\n") {
        return None;
    }
    Some(format!("data:image/png;base64,{}", STANDARD.encode(data)))
}

impl Workspace {
    pub(super) fn shelf(
        &mut self,
        section: &str,
        search: &str,
        offset: usize,
    ) -> io::Result<Shelf> {
        let query = search.trim().to_lowercase();
        match section {
            "comic" => {
                let board = self.store()?.snapshot()?.board;
                Ok(page(
                    board
                        .scenes()
                        .iter()
                        .enumerate()
                        .flat_map(|(scene, s)| {
                            s.panels
                                .iter()
                                .enumerate()
                                .map(move |(panel, note)| (scene + 1, panel + 1, note))
                        })
                        .filter(|(_, _, note)| note.to_lowercase().contains(&query))
                        .map(|(s, p, note)| Card {
                            title: format!("第 {s} 幕 · 分镜 {p}"),
                            detail: note.clone(),
                            thumbnail: None,
                        }),
                    offset,
                ))
            }
            "style" => {
                let rows = [("4.5", Version::V45), ("5", Version::V5)]
                    .into_iter()
                    .flat_map(|(label, version)| {
                        artist_presets::search(version, &query)
                            .into_iter()
                            .map(move |preset| Card {
                                title: format!("NovelAI {label}"),
                                detail: preset.prompt.clone(),
                                thumbnail: None,
                            })
                    });
                Ok(page(rows, offset))
            }
            "outputs" | "materials" => {
                let gallery = match &self.scratch {
                    Some(tmp) => Gallery::new(tmp.path().to_owned()),
                    None => Gallery::local().map_err(Error::other)?,
                };
                let kind = if section == "outputs" {
                    GalleryKind::Output
                } else {
                    GalleryKind::Material
                };
                let listing = gallery.list(kind).map_err(Error::other)?;
                let mut rows = listing
                    .items
                    .into_iter()
                    .filter(|item| item.name.to_lowercase().contains(&query))
                    .skip(offset);
                let cards = rows
                    .by_ref()
                    .take(PAGE)
                    .map(|item| Card {
                        title: item.name,
                        detail: format!("{} × {}", item.width, item.height),
                        thumbnail: thumbnail(&item.thumbnail),
                    })
                    .collect();
                Ok(Shelf {
                    cards,
                    more: rows.next().is_some(),
                    skipped: listing.skipped as u32,
                })
            }
            _ => Err(Error::new(ErrorKind::InvalidInput, "未知的资料分类")),
        }
    }
}
