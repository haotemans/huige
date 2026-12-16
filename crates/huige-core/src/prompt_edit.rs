//! Host-side, selection-scoped edits. No I/O or generation here. Only pass the
//! preview patch to Store::patch_prompt after rechecking focus and permission.
use crate::{
    novelai_prompt::editable_artists,
    prompt_writer::PromptModel,
    sync::{PromptPatch, PromptSnapshot},
    tags::{PromptFormat, Tag, TagCategory},
};
use std::{
    borrow::Cow,
    io::{Error, ErrorKind, Result},
    ops::Range,
};
use unicode_segmentation::{GraphemeCursor, UnicodeSegmentation};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Positive,
    Negative,
}

/// Host-owned selection and locks all refer to this one field at this revision.
/// Offsets are UTF-16 code units, end exclusive, not bytes or glyph counts.
pub struct Selection<'a> {
    pub version: i64,
    pub field: Field,
    pub range: Range<usize>,
    pub expected: &'a str,
    pub locks: &'a [Range<usize>],
}

pub enum Replacement<'a> {
    /// Literal text, including an explicit empty string to delete the selection.
    Text(&'a str),
    /// Pass a resolved catalog result and the user's chosen spelling.
    CatalogTag { tag: &'a Tag, format: PromptFormat },
    /// An independent catalog artist only. The slider uses hundredths to avoid
    /// silently rounding a requested value in WeightedArtist::with_weight.
    ArtistWeight {
        model: PromptModel,
        artist: &'a Tag,
        hundredths: u16,
    },
}

#[derive(Debug, serde::Serialize)]
pub struct Preview {
    pub patch: PromptPatch,
    pub before: Range<usize>,
    pub after: Range<usize>,
    /// Positions after this edit. Adopt only if its patch was saved.
    pub locks: Vec<Range<usize>>,
}

fn invalid(reason: &'static str) -> Error {
    Error::new(ErrorKind::InvalidInput, reason)
}

/// Index the source once, even when many terms are locked. Missing entries
/// deliberately reject carets inside a surrogate pair, ZWJ sequence or accent.
fn boundaries(text: &str) -> impl Fn(&Range<usize>) -> Result<Range<usize>> {
    let mut offsets = vec![None; text.encode_utf16().count() + 1];
    let mut pos = 0;
    offsets[0] = Some(0);
    for (byte, cluster) in text.grapheme_indices(true) {
        pos += cluster.encode_utf16().count();
        offsets[pos] = Some(byte + cluster.len());
    }
    let byte = move |at: usize| {
        offsets
            .get(at)
            .copied()
            .flatten()
            .ok_or_else(|| invalid("选区越界或截断了一个字符"))
    };
    move |span| {
        if span.start > span.end {
            return Err(invalid("选区起止位置颠倒"));
        }
        Ok(byte(span.start)?..byte(span.end)?)
    }
}

impl<'a> Replacement<'a> {
    fn resolve(self, source: &str, bytes: Range<usize>) -> Result<Cow<'a, str>> {
        match self {
            Self::Text(text) => Ok(Cow::Borrowed(text)),
            Self::CatalogTag { tag, format } => tag
                .prompt(format, None)
                .map(Cow::Owned)
                .map_err(|e| Error::new(ErrorKind::InvalidInput, e)),
            Self::ArtistWeight {
                model,
                artist,
                hundredths,
            } => {
                if model != PromptModel::NovelAi {
                    return Err(Error::new(
                        ErrorKind::Unsupported,
                        "当前写词模式不使用 NovelAI 权重",
                    ));
                }
                if artist.category != TagCategory::Artist || !(1..=10_000).contains(&hundredths) {
                    return Err(invalid("需要已选择的画师及编辑器支持的正权重"));
                }
                let matches = |name: &str| name == artist.novelai_candidate || name == artist.name;
                let token = editable_artists(source, matches)
                    .into_iter()
                    .find(|entry| {
                        entry.range == bytes
                            && matches(entry.tag.strip_prefix("artist:").unwrap_or(&entry.tag))
                    })
                    .ok_or_else(|| invalid("请完整选中一个独立的画师标签，含其权重"))?;
                let weight = f32::from(hundredths) / 100.0;
                if token.weight == weight {
                    return Ok(Cow::Owned(source[bytes].to_owned()));
                }
                // An artist ending in space + digits, can turn the closing
                // delimiter into an ambiguous second opening weight.
                let replacement = token.with_weight(weight);
                let parsed = editable_artists(&replacement, matches);
                if !matches!(parsed.as_slice(), [entry]
                    if entry.range == (0..replacement.len())
                        && entry.tag == token.tag && entry.weight == weight)
                {
                    return Err(invalid("替换后无法独立识别此画师及权重，保留原文"));
                }
                Ok(Cow::Owned(replacement))
            }
        }
    }
}

impl Selection<'_> {
    /// Produces an A02 patch for exactly one side, never rebased onto newer input.
    /// Final text validation and the atomic version check belong to the Store.
    pub fn preview(&self, snapshot: &PromptSnapshot, edit: Replacement<'_>) -> Result<Preview> {
        let stale = || Error::new(ErrorKind::WouldBlock, "提示词或选区已更改，请重新选择");
        if self.version != snapshot.version {
            return Err(stale());
        }
        let positive = self.field == Field::Positive;
        let source = if positive {
            &snapshot.positive
        } else {
            &snapshot.negative
        };
        let locate = boundaries(source);
        let bytes = locate(&self.range)?;
        if &source[bytes.clone()] != self.expected {
            return Err(stale());
        }
        let replacement = edit.resolve(source, bytes.clone())?;
        let after = self.range.start..self.range.start + replacement.encode_utf16().count();
        let mut locks = Vec::with_capacity(self.locks.len());
        for lock in self.locks {
            if locate(lock)?.is_empty() {
                return Err(invalid("锁词范围不能为空"));
            }
            if lock.end <= self.range.start {
                locks.push(lock.clone());
            } else if lock.start >= self.range.end {
                let shift = |index| after.end + (index - self.range.end);
                locks.push(shift(lock.start)..shift(lock.end));
            } else {
                return Err(Error::new(ErrorKind::PermissionDenied, "选区与锁词重叠"));
            }
        }
        let mut text = source.clone();
        text.replace_range(bytes.clone(), &replacement);
        // Inserting just a combining mark next to a lock would visually modify it
        // without touching its bytes. Deletion can also join two old clusters.
        for pos in [bytes.start, bytes.start + replacement.len()] {
            let mut cursor = GraphemeCursor::new(pos, text.len(), true);
            if !matches!(cursor.is_boundary(&text, 0), Ok(true)) {
                return Err(invalid("替换内容会与选区外的字符合并"));
            }
        }
        let (positive, negative) = if positive {
            (Some(text), None)
        } else {
            (None, Some(text))
        };
        Ok(Preview {
            patch: PromptPatch {
                expected_version: self.version,
                positive,
                negative,
            },
            before: self.range.clone(),
            after,
            locks,
        })
    }
}
