use anyhow::{Context, Result, anyhow, bail, ensure};
use huige_core::{
    agent::AgentTools,
    novelai_prompt::normalize_novelai_prompt,
    tags::{PromptFormat, TagCatalog, TagOperation, TagQuery, TagResponse},
};
use std::{ffi::OsString, path::Path};

const USAGE: &str = "用法: huige tag license | artist-presets <5|4.5> [artist] | install <tags.sqlite> | <search|resolve|translate|validate|related> <tag> [artist|character|general] | normalize-novelai <prompt> | format <tag> <artist|character|general> <novelai|danbooru> [weight]";

pub fn run(mut args: impl Iterator<Item = OsString>) -> Result<()> {
    let action = args.next().context(USAGE)?;
    let action = action.to_str().context(USAGE)?;
    if action == "license" {
        ensure!(args.next().is_none(), "{USAGE}");
        println!(
            "{}",
            serde_json::json!({
                "source": "https://github.com/amenorira/danbooru-tags-data-zh",
                "license": include_str!("../../../crates/huige-core/data/LICENSE-danbooru-tags-data-zh")
            })
        );
        return Ok(());
    }
    let input = args.next().context(USAGE)?;
    if action == "artist-presets" {
        use huige_core::artist_presets::Version;
        let version = match input.to_str() {
            Some("5") => Version::V5,
            Some("4.5") => Version::V45,
            _ => bail!("{USAGE}"),
        };
        let query = args.next().unwrap_or_default();
        ensure!(args.next().is_none(), "{USAGE}");
        let presets = AgentTools::artist_presets(version, query.to_str().context(USAGE)?);
        println!("{}", serde_json::to_string(&presets)?);
        return Ok(());
    }
    if action == "normalize-novelai" {
        ensure!(args.next().is_none(), "{USAGE}");
        let prompt = input.to_str().context("提示词必须为 UTF-8")?;
        println!(
            "{}",
            serde_json::json!({ "prompt": normalize_novelai_prompt(prompt)? })
        );
        return Ok(());
    }
    let path = TagCatalog::default_path()?;
    if action == "install" {
        ensure!(args.next().is_none(), "{USAGE}");
        TagCatalog::install(Path::new(&input), &path)?;
        println!("{}", serde_json::json!({ "path": path }));
        return Ok(());
    }

    let text = input.to_str().context("标签必须为 UTF-8")?;
    let category = args
        .next()
        .map(|category| {
            category
                .to_str()
                .context(USAGE)?
                .parse()
                .map_err(|error| anyhow!("{error}"))
        })
        .transpose()?;

    if action == "format" {
        let category = category.context(USAGE)?;
        let format = match args.next().as_deref().and_then(|value| value.to_str()) {
            Some("novelai") => PromptFormat::NovelAi,
            Some("danbooru") => PromptFormat::Danbooru,
            _ => bail!("{USAGE}"),
        };
        let weight = args
            .next()
            .map(|weight| {
                weight
                    .to_str()
                    .context(USAGE)?
                    .parse::<f32>()
                    .context("无效的数字权重")
            })
            .transpose()?;
        ensure!(args.next().is_none(), "{USAGE}");
        let db = TagCatalog::with_bundled(&path)?;
        let TagResponse::Tags(tags) = AgentTools::query_tags(
            &db,
            TagQuery {
                operation: TagOperation::Resolve,
                text,
                category: Some(category),
                limit: 2,
            },
        )?
        else {
            unreachable!("resolve returns tags")
        };
        let tag = tags
            .iter()
            .find(|tag| tag.name == text)
            .or_else(|| (tags.len() == 1).then(|| &tags[0]))
            .context("标签未找到或别名匹配多条，请提供 Danbooru 原名")?;
        println!(
            "{}",
            serde_json::json!({ "prompt": tag.prompt(format, weight)? })
        );
        return Ok(());
    }

    ensure!(args.next().is_none(), "{USAGE}");
    let operation = match action {
        "search" => TagOperation::Search,
        "resolve" => TagOperation::Resolve,
        "translate" => TagOperation::Translate,
        "validate" => TagOperation::Validate,
        "related" => TagOperation::Related,
        _ => bail!("{USAGE}"),
    };
    let db = TagCatalog::with_bundled(&path)?;
    let result = AgentTools::query_tags(
        &db,
        TagQuery {
            operation,
            text,
            category,
            limit: 20,
        },
    )?;
    println!("{}", serde_json::to_string(&result)?);
    Ok(())
}
