use huige_core::{
    gallery::{Gallery, GalleryKind},
    image_parameters::{NovelAiImageParameters as Parameters, PngProvenance as Report, Setting},
};
use png::text_metadata::{ITXtChunk, ZTXtChunk};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    path::Path,
};

fn comment() -> Value {
    json!({
        "prompt":"旅人，星空", "uc":"", "seed":u64::MAX, "scale":6.5, "steps":32,
        "sampler":"k_euler_ancestral", "width":1, "height":1,
        "private":"ignored", "api_key":"synthetic-never-publish", "model":"not-verified"
    })
}

fn fixture(path: &Path, text: &str, duplicate: Option<&str>) {
    let mut encoder = png::Encoder::new(File::create(path).unwrap(), 1, 1);
    encoder
        .add_text_chunk("Software".into(), "NovelAI".into())
        .unwrap();
    if let Some(key) = duplicate {
        encoder.add_ztxt_chunk(key.into(), "Other".into()).unwrap();
    }
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(&[0]).unwrap();
    // Metadata may follow IDAT; detect duplicates across encodings and positions.
    let mut chunk = ITXtChunk::new("Comment", text);
    chunk.compressed = true;
    writer.write_text_chunk(&chunk).unwrap();
    writer.finish().unwrap();
}

#[test]
fn gallery_reopen_reports_only_evidence_and_respects_the_saved_size() {
    let dir = tempfile::tempdir().unwrap();
    let png = dir.path().join("private.png");
    let mut settings = comment();
    settings["width"] = json!(896);
    settings["height"] = json!(1152);
    fixture(&png, &settings.to_string(), None);
    let gallery = Gallery::new(dir.path().into());
    gallery.import(GalleryKind::Output, &png).unwrap();
    let listing = Gallery::new(dir.path().into())
        .list(GalleryKind::Output)
        .unwrap();
    let original = &listing.items[0].original;
    let before = fs::read(original).unwrap();
    let inspection = Parameters::inspect_png(original);
    assert_eq!(
        serde_json::to_value(&inspection.provenance).unwrap(),
        json!({
            "status":"novel_ai","can_apply":true,"missing":[],"unsupported":[],"dimensions_match":false
        })
    );
    let recovered = inspection.settings.unwrap();
    assert_eq!(recovered.prompt, "旅人，星空");
    assert!(recovered.negative_prompt.is_empty());
    assert_eq!(recovered.seed, u64::MAX);
    assert_eq!((recovered.width, recovered.height), (896, 1152));
    assert_eq!(Parameters::read_png(original), Some(recovered));
    assert_eq!(fs::read(original).unwrap(), before);
}

#[test]
fn missing_is_distinct_from_zero_or_an_unsupported_value() {
    let dir = tempfile::tempdir().unwrap();
    let png = dir.path().join("partial.png");
    let mut settings = comment();
    settings["seed"] = json!(0);
    fixture(&png, &settings.to_string(), None);
    assert_eq!(Parameters::read_png(&png).unwrap().seed, 0);
    settings.as_object_mut().unwrap().remove("seed");
    settings["uc"] = Value::Null;
    settings["width"] = Value::Null;
    settings["scale"] = json!(31);
    settings["sampler"] = json!("not-registered");
    settings["steps"] = json!(0);
    fixture(&png, &settings.to_string(), None);
    let inspection = Parameters::inspect_png(&png);
    assert_eq!(
        inspection.provenance,
        Report::NovelAi {
            can_apply: false,
            missing: vec![Setting::NegativePrompt, Setting::Seed, Setting::Width],
            unsupported: vec![Setting::Sampler, Setting::Cfg, Setting::Steps],
            dimensions_match: None,
        }
    );
    assert!(inspection.settings.is_none());
    assert!(Parameters::read_png(&png).is_none());
}

#[test]
fn conflicting_fields_and_positional_json_do_not_silently_choose_a_source() {
    let dir = tempfile::tempdir().unwrap();
    let png = dir.path().join("conflict.png");
    for key in ["Software", "Comment"] {
        fixture(&png, &comment().to_string(), Some(key));
        assert_eq!(
            Parameters::inspect_png(&png).provenance,
            Report::AmbiguousText
        );
        assert!(Parameters::read_png(&png).is_none());
    }
    for text in [
        r#"["s","",1,5,22,"k_euler",1,1]"#,
        r#"{"seed":1,"seed":2}"#,
        r#"{"steps":"1"}"#,
    ] {
        fixture(&png, text, None);
        assert_eq!(
            Parameters::inspect_png(&png).provenance,
            Report::InvalidMetadata
        );
    }
}

#[test]
fn compressed_metadata_limits_apply_to_both_encodings_and_old_entry() {
    let dir = tempfile::tempdir().unwrap();
    let png = dir.path().join("large.png");
    let mut settings = comment();
    settings["prompt"] = json!("x".repeat(512 * 1024));
    let text = settings.to_string();
    fixture(&png, &text, None);
    assert_eq!(
        Parameters::inspect_png(&png).provenance,
        Report::InvalidMetadata
    );
    assert!(Parameters::read_png(&png).is_none());
    let mut encoder = png::Encoder::new(File::create(&png).unwrap(), 1, 1);
    encoder
        .add_text_chunk("Software".into(), "NovelAI".into())
        .unwrap();
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(&[0]).unwrap();
    writer
        .write_text_chunk(&ZTXtChunk::new("Comment", text))
        .unwrap();
    writer.finish().unwrap();
    assert_eq!(
        Parameters::inspect_png(&png).provenance,
        Report::InvalidMetadata
    );
    assert!(Parameters::read_png(&png).is_none());
}

#[test]
fn read_limits_missing_files_crc_and_truncation_never_expose_settings() {
    let dir = tempfile::tempdir().unwrap();
    let png = dir.path().join("read.png");
    assert_eq!(
        Parameters::inspect_png(&png).provenance,
        Report::Unavailable
    );
    File::create(&png)
        .unwrap()
        .set_len(128 * 1024 * 1024 + 1)
        .unwrap();
    assert_eq!(Parameters::inspect_png(&png).provenance, Report::ReadLimit);
    assert!(Parameters::read_png(&png).is_none());
    fixture(&png, &comment().to_string(), None);
    let mut bytes = fs::read(&png).unwrap();
    fs::write(&png, &bytes[..bytes.len() - 12]).unwrap();
    assert_eq!(Parameters::inspect_png(&png).provenance, Report::InvalidPng);
    let crc = bytes.len() - 13;
    bytes[crc] ^= 1;
    fs::write(&png, bytes).unwrap();
    assert_eq!(Parameters::inspect_png(&png).provenance, Report::InvalidPng);
}

#[test]
fn ordinary_png_metadata_is_not_inferred_from_file_name_or_software_alone() {
    let dir = tempfile::tempdir().unwrap();
    let png = dir.path().join("NovelAI.png");
    for (software, expected) in [
        (None, Report::MissingSoftware),
        (Some("Other"), Report::UnsupportedSoftware),
        (Some("NovelAI"), Report::MissingComment),
    ] {
        let mut encoder = png::Encoder::new(File::create(&png).unwrap(), 1, 1);
        if let Some(name) = software {
            encoder
                .add_text_chunk("Software".into(), name.into())
                .unwrap();
        }
        encoder
            .add_text_chunk("Description".into(), "Not generation evidence".into())
            .unwrap();
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&[0]).unwrap();
        writer.finish().unwrap();
        let inspection = Parameters::inspect_png(&png);
        assert_eq!(inspection.provenance, expected);
        assert!(inspection.settings.is_none());
    }
}
