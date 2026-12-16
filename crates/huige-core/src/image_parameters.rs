use std::{
    fs::File,
    io::{BufRead, BufReader, Read},
    path::Path,
};

use serde::{Deserialize, Serialize};

use crate::generation_settings::{
    NOVELAI_CFG_MAX, NOVELAI_CFG_MIN, NOVELAI_STEPS_MAX, NOVELAI_STEPS_MIN, NovelAiSampler,
};

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct NovelAiImageParameters {
    pub prompt: String,
    pub negative_prompt: String,
    pub seed: u64,
    pub cfg: f32,
    pub steps: u32,
    pub sampler: NovelAiSampler,
    pub width: u32,
    pub height: u32,
}

/// Only names are exposed in the report. Parameters and raw PNG text do not
/// belong in logs or a low-privilege inspection result.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Setting {
    Prompt,
    NegativePrompt,
    Seed,
    Cfg,
    Steps,
    Sampler,
    Width,
    Height,
}

/// Local evidence from a PNG, NOT an authenticated receipt, model version,
/// or a claim that identical settings reproduce identical pixels.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum PngProvenance {
    Unavailable,
    ReadLimit,
    InvalidPng,
    MissingSoftware,
    UnsupportedSoftware,
    AmbiguousText,
    MissingComment,
    InvalidMetadata,
    NovelAi {
        can_apply: bool,
        missing: Vec<Setting>,
        unsupported: Vec<Setting>,
        dimensions_match: Option<bool>,
    },
}

/// The settings may carry private prompt text; serialize only `provenance`
/// unless the user has explicitly requested the parameters.
pub struct PngInspection {
    pub provenance: PngProvenance,
    pub settings: Option<NovelAiImageParameters>,
}

#[derive(Deserialize)]
struct NovelAiComment {
    prompt: Option<String>,
    uc: Option<String>,
    seed: Option<u64>,
    scale: Option<f32>,
    steps: Option<u32>,
    sampler: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
}

impl NovelAiComment {
    fn inspect(self, info: &png::Info<'_>) -> PngInspection {
        let mut missing = Vec::new();
        for (field, absent) in [
            (Setting::Prompt, self.prompt.is_none()),
            (Setting::NegativePrompt, self.uc.is_none()),
            (Setting::Seed, self.seed.is_none()),
            (Setting::Cfg, self.scale.is_none()),
            (Setting::Steps, self.steps.is_none()),
            (Setting::Sampler, self.sampler.is_none()),
            (Setting::Width, self.width.is_none()),
            (Setting::Height, self.height.is_none()),
        ] {
            if absent {
                missing.push(field);
            }
        }
        let mut unsupported = Vec::new();
        let sampler = self
            .sampler
            .as_deref()
            .and_then(NovelAiSampler::from_novelai_id);
        if self.sampler.is_some() && sampler.is_none() {
            unsupported.push(Setting::Sampler);
        }
        if self
            .scale
            .is_some_and(|v| !(NOVELAI_CFG_MIN..=NOVELAI_CFG_MAX).contains(&v))
        {
            unsupported.push(Setting::Cfg);
        }
        if self
            .steps
            .is_some_and(|v| !(NOVELAI_STEPS_MIN..=NOVELAI_STEPS_MAX).contains(&v))
        {
            unsupported.push(Setting::Steps);
        }
        if self.width == Some(0) {
            unsupported.push(Setting::Width);
        }
        if self.height == Some(0) {
            unsupported.push(Setting::Height);
        }
        let dimensions_match = self
            .width
            .zip(self.height)
            .map(|size| size == (info.width, info.height));
        let settings = (|| {
            if !unsupported.is_empty() {
                return None;
            }
            Some(NovelAiImageParameters {
                prompt: self.prompt?,
                negative_prompt: self.uc?,
                seed: self.seed?,
                cfg: self.scale?,
                steps: self.steps?,
                sampler: sampler?,
                width: self.width?,
                height: self.height?,
            })
        })();
        PngInspection {
            provenance: PngProvenance::NovelAi {
                can_apply: settings.is_some(),
                missing,
                unsupported,
                dimensions_match,
            },
            settings,
        }
    }
}

impl NovelAiImageParameters {
    /// Reads a saved NovelAI PNG. Missing, invalid, or unsupported settings return None.
    pub fn read_png(path: &Path) -> Option<Self> {
        Self::inspect_png(path).settings
    }

    /// Inspect once so the diagnostics and recovered settings refer to the same read.
    pub fn inspect_png(path: &Path) -> PngInspection {
        inspect_file(path).unwrap_or_else(|provenance| PngInspection {
            provenance,
            settings: None,
        })
    }
}

const MAX_FILE: u64 = 128 * 1024 * 1024;
const MAX_METADATA: u32 = 8 * 1024 * 1024;
const MAX_CHUNKS: u32 = 65_536;
const MAX_COMMENT: usize = 512 * 1024;

fn inspect_file(path: &Path) -> Result<PngInspection, PngProvenance> {
    use PngProvenance::*;
    use png::{Decoded, chunk};

    if !path.is_file() {
        return Err(Unavailable);
    }
    let file = File::open(path).map_err(|_| Unavailable)?;
    let metadata = file.metadata().map_err(|_| Unavailable)?;
    if !metadata.is_file() {
        return Err(Unavailable);
    }
    if metadata.len() > MAX_FILE {
        return Err(ReadLimit);
    }
    // Stream until IEND, including metadata after IDAT. Passing None skips
    // pixel inflation. Also cap actual reads in case the file grows.
    let mut input = BufReader::new(file.take(MAX_FILE));
    let mut decoder = png::StreamingDecoder::new();
    decoder.set_ignore_iccp_chunk(true);
    decoder.set_skip_ancillary_crc_failures(false);
    let mut metadata_left = MAX_METADATA;
    let mut chunks_left = MAX_CHUNKS;
    let mut has_image = false;
    loop {
        let buf = input.fill_buf().map_err(|_| Unavailable)?;
        if buf.is_empty() {
            return Err(InvalidPng);
        }
        let (used, result) = decoder.update(buf, None).map_err(|_| InvalidPng)?;
        input.consume(used);
        match result {
            Decoded::ChunkBegin(size, kind) => {
                chunks_left = chunks_left.checked_sub(1).ok_or(ReadLimit)?;
                if kind == chunk::IDAT {
                    has_image |= size > 0;
                } else if kind != chunk::fdAT {
                    metadata_left = metadata_left.checked_sub(size).ok_or(ReadLimit)?;
                }
            }
            Decoded::ChunkComplete(chunk::IEND) if has_image => break,
            Decoded::BadAncillaryChunk(_) | Decoded::ChunkComplete(chunk::IEND) => {
                return Err(InvalidPng);
            }
            // The decoder may finish the previous IDAT without consuming
            // the next header; an empty IDAT can also advance state without
            // consuming input. The chunk budget applies in both cases.
            Decoded::ImageDataFlushed | Decoded::ImageData => {}
            _ if used == 0 => return Err(InvalidPng),
            _ => {}
        }
    }
    let info = decoder.info().ok_or(InvalidPng)?;
    let software = png_text(info, "Software", 256)?.ok_or(MissingSoftware)?;
    if !software.trim().eq_ignore_ascii_case("NovelAI") {
        return Err(UnsupportedSoftware);
    }
    let text = png_text(info, "Comment", MAX_COMMENT)?.ok_or(MissingComment)?;
    // Serde's default struct reader would also accept an ordered JSON array.
    if !text.trim_start().starts_with('{') {
        return Err(InvalidMetadata);
    }
    let comment: NovelAiComment = serde_json::from_str(&text).map_err(|_| InvalidMetadata)?;
    Ok(comment.inspect(info))
}

fn png_text(
    info: &png::Info<'_>,
    keyword: &str,
    limit: usize,
) -> Result<Option<String>, PngProvenance> {
    use PngProvenance::*;
    let mut result = None;
    for chunk in info
        .uncompressed_latin1_text
        .iter()
        .filter(|c| c.keyword == keyword)
    {
        if result.is_some() {
            return Err(AmbiguousText);
        }
        if chunk.text.len() > limit {
            return Err(ReadLimit);
        }
        result = Some(chunk.text.clone());
    }
    // png 0.18 get_text alone does not impose a decompressed-size bound.
    // Normalize to the uncompressed representation first, on both encodings.
    for chunk in info
        .compressed_latin1_text
        .iter()
        .filter(|c| c.keyword == keyword)
    {
        if result.is_some() {
            return Err(AmbiguousText);
        }
        let mut chunk = chunk.clone();
        chunk
            .decompress_text_with_limit(limit)
            .map_err(|_| InvalidMetadata)?;
        result = Some(chunk.get_text().map_err(|_| InvalidMetadata)?);
    }
    for chunk in info.utf8_text.iter().filter(|c| c.keyword == keyword) {
        if result.is_some() {
            return Err(AmbiguousText);
        }
        let mut chunk = chunk.clone();
        chunk
            .decompress_text_with_limit(limit)
            .map_err(|_| InvalidMetadata)?;
        result = Some(chunk.get_text().map_err(|_| InvalidMetadata)?);
    }
    if result.as_ref().is_some_and(|s| s.len() > limit) {
        return Err(ReadLimit);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn write_png(path: &Path, software: &str, mut comment: serde_json::Value, sampler: &str) {
        comment["sampler"] = json!(sampler);
        let mut encoder = png::Encoder::new(File::create(path).unwrap(), 1, 1);
        encoder
            .add_ztxt_chunk("Software".into(), software.into())
            .unwrap();
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&[0]).unwrap();
        writer
            .write_text_chunk(&png::text_metadata::ITXtChunk::new(
                "Comment",
                comment.to_string(),
            ))
            .unwrap();
        writer.finish().unwrap();
    }

    #[test]
    fn reads_saved_settings_after_gallery_import_and_reopen() {
        use crate::gallery::{Gallery, GalleryKind};

        let folder = tempfile::tempdir().unwrap();
        let source = folder.path().join("nai.png");
        let comment = json!({
            "prompt": "1.25::artist:mika pikazo ::, 花",
            "uc": "低质量",
            "seed": 4193841233_u64,
            "scale": 6.5,
            "steps": 32,
            "width": 896,
            "height": 1152,
        });
        write_png(&source, "NovelAI", comment, "k_euler_ancestral");
        Gallery::new(folder.path().into())
            .import(GalleryKind::Output, &source)
            .unwrap();
        std::fs::remove_file(source).unwrap();

        let listing = Gallery::new(folder.path().into())
            .list(GalleryKind::Output)
            .unwrap();
        let parameters = NovelAiImageParameters::read_png(&listing.items[0].original).unwrap();
        assert_eq!(
            parameters,
            NovelAiImageParameters {
                prompt: "1.25::artist:mika pikazo ::, 花".into(),
                negative_prompt: "低质量".into(),
                seed: 4193841233,
                cfg: 6.5,
                steps: 32,
                sampler: NovelAiSampler::EulerAncestral,
                width: 896,
                height: 1152,
            }
        );
    }

    #[test]
    fn leaves_plain_and_unsupported_pngs_available_for_preview_only() {
        let folder = tempfile::tempdir().unwrap();
        let source = folder.path().join("sample.png");
        image::RgbImage::new(8, 8).save(&source).unwrap();
        assert!(NovelAiImageParameters::read_png(&source).is_none());

        let mut comment = json!({
            "prompt": "1girl",
            "uc": "",
            "seed": 0,
            "scale": 5,
            "steps": 28,
            "width": 832,
            "height": 1216,
        });
        write_png(&source, "Other renderer", comment.clone(), "k_euler");
        assert!(NovelAiImageParameters::read_png(&source).is_none());
        write_png(&source, "NovelAI", comment.clone(), "unknown");
        assert!(NovelAiImageParameters::read_png(&source).is_none());
        comment["steps"] = json!(0);
        write_png(&source, "NovelAI", comment, "k_euler");
        assert!(NovelAiImageParameters::read_png(&source).is_none());
    }
}
