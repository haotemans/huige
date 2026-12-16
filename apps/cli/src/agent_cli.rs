use anyhow::{Context, Result, bail, ensure};
use huige_core::sync::{Origin, Store};
use huige_core::{
    agent_tools::{SelectedPanel, ToolCall, ToolContext, dispatch, prompt, tool_registry},
    tags::TagCatalog,
};
use std::ffi::OsString;

pub fn run(mut args: impl Iterator<Item = OsString>) -> Result<()> {
    const USAGE: &str = "用法: huige agent tools [--prompt-only] | tool-call <JSON> | tool-call - --prompt-only | snapshot | events <版本> | watch <版本> | apply <版本> <JSON> --approve | comic-note <操作>";
    match args.next().as_deref().and_then(|arg| arg.to_str()) {
        Some("tools") => {
            let registry = match args.next().as_deref() {
                None => tool_registry(),
                Some(flag) if flag == "--prompt-only" && args.next().is_none() => {
                    prompt::registry()
                }
                _ => bail!("{USAGE}"),
            };
            println!("{}", serde_json::to_string_pretty(&registry)?);
        }
        Some("tool-call") => {
            let json = args.next().context(USAGE)?;
            if json == "-" {
                // Keep prompt text out of the process list. Only the host selects the profile.
                ensure!(
                    args.next().as_deref() == Some("--prompt-only".as_ref())
                        && args.next().is_none(),
                    "{USAGE}"
                );
                return prompt_call();
            }
            ensure!(args.next().is_none(), "{USAGE}");
            let call: ToolCall =
                serde_json::from_str(json.to_str().context("工具调用必须为 UTF-8")?)?;
            let catalog = if matches!(&call, ToolCall::LookupTag(_)) {
                Some(TagCatalog::with_bundled(&TagCatalog::default_path()?)?)
            } else {
                None
            };
            let state = if matches!(call, ToolCall::ReadSelectedPanel(_)) {
                Some(Store::local()?.snapshot()?)
            } else {
                None
            };
            let sample = state
                .as_ref()
                .filter(|s| {
                    s.text
                        .selected
                        .is_some_and(|selection| selection.scene.is_none())
                })
                .and_then(|s| s.selected());
            let selected = state
                .as_ref()
                .and_then(|s| {
                    s.selected_story_note()
                        .map(|(scene, panel, note)| SelectedPanel::Story {
                            scene,
                            panel,
                            note,
                            version: s.version,
                        })
                })
                .or_else(|| {
                    sample
                        .as_ref()
                        .map(|(index, dialogue)| SelectedPanel::Sample {
                            index: *index,
                            dialogue,
                        })
                });
            let result = dispatch(
                call,
                ToolContext {
                    catalog: catalog.as_ref(),
                    selected,
                },
            )
            .map_err(|error| anyhow::anyhow!("{error}"))?;
            println!("{}", serde_json::to_string(&result)?);
        }
        Some("comic-note") => return comic_note(args),
        Some("snapshot") => {
            ensure!(args.next().is_none(), "{USAGE}");
            println!("{}", serde_json::to_string(&Store::local()?.snapshot()?)?);
        }
        Some(mode @ ("events" | "watch" | "apply")) => {
            let mut version = args
                .next()
                .context(USAGE)?
                .to_str()
                .context(USAGE)?
                .parse::<i64>()?;
            ensure!(version >= 0, "{USAGE}");
            if mode == "apply" {
                let command =
                    serde_json::from_str(args.next().context(USAGE)?.to_str().context(USAGE)?)?;
                ensure!(
                    args.next().as_deref() == Some("--approve".as_ref()) && args.next().is_none(),
                    "{USAGE}"
                );
                let state = Store::local()?.apply(version, command, Origin::Cli)?;
                println!("{}", serde_json::to_string(&state)?);
            } else {
                ensure!(args.next().is_none(), "{USAGE}");
                let store = Store::local()?;
                loop {
                    let batch = store.events(version)?;
                    for event in &batch {
                        println!("{}", serde_json::to_string(event)?);
                        version = event.version;
                    }
                    if batch.is_empty() {
                        if mode == "events" {
                            break;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(250));
                    }
                }
            }
        }
        _ => bail!("{USAGE}"),
    }
    Ok(())
}

fn prompt_call() -> Result<()> {
    use std::io::Read;
    const LIMIT: u64 = 256 * 1024;
    let mut bytes = Vec::new();
    std::io::stdin()
        .lock()
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= LIMIT, "提示词工具请求过大");
    let call = prompt::decode(&bytes).map_err(anyhow::Error::msg)?;
    let snapshot = Store::local_prompt_snapshot()?;
    let reply = prompt::dispatch(call, &snapshot).map_err(anyhow::Error::msg)?;
    println!("{}", serde_json::to_string(&reply)?);
    Ok(())
}

fn comic_note(mut args: impl Iterator<Item = OsString>) -> Result<()> {
    const USAGE: &str = "用法: huige agent comic-note pending | receipt <ID> | stage <版本> <幕> <格> <备注> | approve <版本> <ID> --approve | discard <ID> --approve | undo <版本> <ID> --approve";
    fn next(args: &mut impl Iterator<Item = OsString>) -> Result<String> {
        args.next()
            .context(USAGE)?
            .into_string()
            .map_err(|_| anyhow::anyhow!("参数必须为 UTF-8"))
    }
    fn end(args: &mut impl Iterator<Item = OsString>, approval: bool) -> Result<()> {
        if approval {
            ensure!(
                args.next().as_deref() == Some("--approve".as_ref()),
                "{USAGE}"
            );
        }
        ensure!(args.next().is_none(), "{USAGE}");
        Ok(())
    }

    let op = next(&mut args)?;
    let result = match op.as_str() {
        "pending" => {
            end(&mut args, false)?;
            serde_json::to_value(Store::local()?.pending_comic_note()?)?
        }
        "receipt" => {
            let id = next(&mut args)?.parse()?;
            end(&mut args, false)?;
            serde_json::to_value(Store::local()?.comic_note_receipt(id)?)?
        }
        "stage" => {
            let version = next(&mut args)?.parse()?;
            let scene = next(&mut args)?.parse()?;
            let panel = next(&mut args)?.parse()?;
            let text = next(&mut args)?;
            end(&mut args, false)?;
            serde_json::to_value(Store::local()?.stage_comic_note(version, scene, panel, text)?)?
        }
        "approve" | "undo" => {
            let version = next(&mut args)?.parse()?;
            let id = next(&mut args)?.parse()?;
            end(&mut args, true)?;
            let mut store = Store::local()?;
            let receipt = if op == "approve" {
                store.approve_comic_note(version, id)?
            } else {
                store.undo_comic_note(version, id)?
            };
            serde_json::to_value(receipt)?
        }
        "discard" => {
            let id: i64 = next(&mut args)?.parse()?;
            end(&mut args, true)?;
            Store::local()?.discard_comic_note(id)?;
            serde_json::json!({"id": id, "discarded": true})
        }
        _ => bail!("{USAGE}"),
    };
    println!("{}", serde_json::to_string(&result)?);
    Ok(())
}
