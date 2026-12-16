//! Offline integration: real Core/SQLite and bounded Agent, synthetic providers only.
use huige_agent::intent::{
    Focus, GenerationInput, IllustrationTurn, Intent, PromptFields, TextOutcome, apply_local_brief,
};
use huige_core::{
    prompt_writer::PromptModel,
    sync::{Origin, PromptPatch, Store},
};
use huige_provider::ToolProvider;
use serde_json::{Value, json};
use std::{
    cell::Cell,
    io::{self, ErrorKind},
};

fn focus() -> Focus {
    Focus {
        project_id: "p-1".into(),
        session_id: "s-2".into(),
        model: PromptModel::Anima,
        revision: 9,
    }
}

fn live() -> Option<Focus> {
    Some(focus())
}

fn generate() -> Intent {
    Intent::GenerateOne {
        operation_id: "image-9".into(),
    }
}

fn gui_edit(store: &mut Store, version: i64, positive: &str) {
    store
        .patch_prompt(
            PromptPatch {
                expected_version: version,
                positive: Some(positive.to_owned()),
                negative: Some("保留负向".into()),
            },
            Origin::Gui,
        )
        .unwrap();
}

fn call(id: u32, name: &str, args: Value) -> Value {
    json!({"tool_calls":[{"id":id.to_string(),"type":"function",
        "function":{"name":name,"arguments":args.to_string()}}]})
}

/// A deterministic text-model double, including the normal tool-call checks.
struct FakeText<F>(F);
impl<F: Fn(usize) -> Value> ToolProvider for FakeText<F> {
    fn turn(&self, _: &str, messages: &[Value], tools: &[Value]) -> io::Result<Value> {
        assert!(tools.iter().all(|t| matches!(
            t["function"]["name"].as_str(),
            Some("read_illustration_prompt" | "plan_task" | "propose_illustration_prompt")
        )));
        Ok(self.0(messages.len()))
    }
}

fn scripted(step: usize, proposal: Value) -> Value {
    match step {
        2 => call(1, "read_illustration_prompt", json!({})),
        4 => call(
            2,
            "plan_task",
            json!({"title":"写提示词","steps":["优化构图"]}),
        ),
        6 => call(3, "propose_illustration_prompt", proposal),
        _ => panic!("unexpected extra call"),
    }
}

fn assert_error<T>(result: io::Result<T>, kind: ErrorKind) {
    match result {
        Err(error) => assert_eq!(error.kind(), kind, "{error}"),
        Ok(_) => panic!("expected {kind:?}"),
    }
}

#[test]
fn structured_brief_writes_only_prompts_and_supports_undo_after_restart() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("test.sqlite");
    let mut store = Store::open(&db)?;
    gui_edit(&mut store, 0, "手工初稿");
    let result = apply_local_brief(
        &mut store,
        PromptModel::Anima,
        1,
        "质量：masterpiece\n画师：mika pikazo\n画师：.sin\n描述：A cloud above the sea.",
    )?;
    assert_eq!(
        result.positive,
        "masterpiece, @mika pikazo and @.sin\nA cloud above the sea."
    );
    assert_eq!(result.negative, "保留负向");
    assert_error(
        apply_local_brief(&mut store, PromptModel::Anima, 1, "主体：过期"),
        ErrorKind::WouldBlock,
    );
    assert_error(
        apply_local_brief(&mut store, PromptModel::NovelAi, 2, "错误输入"),
        ErrorKind::InvalidInput,
    );
    drop(store);
    let mut reopened = Store::open(&db)?;
    assert_eq!(reopened.prompt_snapshot()?, result);
    assert_eq!(
        reopened.undo_prompt(2, 2, Origin::Gui)?.positive,
        "手工初稿"
    );
    Ok(())
}

#[test]
fn explicit_prompt_then_manual_edit_then_separate_authorized_fake_generation() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("test.sqlite");
    let mut agent = Store::open(&db)?;
    let mut gui = Store::open(&db)?;
    gui_edit(&mut gui, 0, "手工初稿");
    let count = Cell::new(0);
    let fake_image_provider = |input: GenerationInput<'_>| {
        count.set(count.get() + 1);
        assert_eq!(input.positive, "用户刚刚修改");
        assert_eq!(input.negative, "保留负向");
        assert_eq!(input.focus, &focus());
        assert_eq!(input.operation_id, "image-9");
        assert_eq!(input.prompt_version, 3);
        Ok("fake-provider:accepted")
    };
    let prompt = IllustrationTurn::begin(
        &mut agent,
        1,
        focus(),
        Intent::PromptOnly(PromptFields::Positive),
    )?;
    let text = FakeText(|step| {
        scripted(
            step,
            json!({"positive":"new light","negative":"unrequested"}),
        )
    });
    let outcome = prompt.run_text(&text, "text-test", "生成提示词，不要生成图片", live)?;
    let TextOutcome::Updated(updated) = outcome else {
        panic!("editor not updated")
    };
    let changes = gui.prompt_changes(1)?;
    assert_eq!(changes.events.len(), 1);
    assert!(matches!(changes.events[0].origin, Origin::Agent));
    assert_eq!(changes.snapshot, updated);
    assert_eq!(
        (&*updated.positive, &*updated.negative),
        ("new light", "保留负向")
    );
    for intent in [Intent::Analyze, Intent::PromptOnly(PromptFields::Both)] {
        let wrong = IllustrationTurn::begin(&mut agent, 2, focus(), intent)?;
        assert_error(
            wrong
                .authorize_image(&live, |_| panic!("must not ask for image permission"))
                .and_then(|permit| permit.dispatch(&live, fake_image_provider)),
            ErrorKind::PermissionDenied,
        );
    }
    gui_edit(&mut gui, 2, "用户刚刚修改");
    let denied = IllustrationTurn::begin(&mut agent, 3, focus(), generate())?;
    assert_error(
        denied
            .authorize_image(&live, |_| false)
            .and_then(|permit| permit.dispatch(&live, fake_image_provider)),
        ErrorKind::PermissionDenied,
    );
    assert_eq!(count.get(), 0);
    let request = IllustrationTurn::begin(&mut agent, 3, focus(), generate())?;
    let permit = request.authorize_image(&live, |input| {
        input.prompt_version == 3
            && input.operation_id == "image-9"
            && input.positive == "用户刚刚修改"
    })?;
    assert_eq!(
        permit.dispatch(&live, fake_image_provider)?,
        "fake-provider:accepted"
    );
    assert_eq!(count.get(), 1);
    assert!(gui.prompt_changes(3)?.events.is_empty());
    Ok(())
}

#[test]
fn stale_cancelled_or_retargeted_turns_cannot_dispatch() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("test.sqlite");
    let mut agent = Store::open(&db)?;
    let mut gui = Store::open(&db)?;
    let never = |_: GenerationInput<'_>| -> io::Result<()> { panic!("unexpected image dispatch") };
    for (change, kind) in [
        (None, ErrorKind::Interrupted),
        (
            Some(Focus {
                project_id: "other".into(),
                ..focus()
            }),
            ErrorKind::WouldBlock,
        ),
        (
            Some(Focus {
                session_id: "other".into(),
                ..focus()
            }),
            ErrorKind::WouldBlock,
        ),
        (
            Some(Focus {
                model: PromptModel::NovelAi,
                ..focus()
            }),
            ErrorKind::WouldBlock,
        ),
        (
            Some(Focus {
                revision: 11,
                ..focus()
            }),
            ErrorKind::WouldBlock,
        ),
    ] {
        let permit = IllustrationTurn::begin(&mut agent, 0, focus(), generate())?
            .authorize_image(&live, |_| true)?;
        assert_error(permit.dispatch(&|| change.clone(), never), kind);
    }
    let cancelled = IllustrationTurn::begin(&mut agent, 0, focus(), generate())?;
    assert_error(
        cancelled.authorize_image(&|| None, |_| panic!()),
        ErrorKind::Interrupted,
    );
    let permit = IllustrationTurn::begin(&mut agent, 0, focus(), generate())?
        .authorize_image(&live, |_| true)?;
    gui_edit(&mut gui, 0, "编辑过");
    assert_error(permit.dispatch(&live, never), ErrorKind::WouldBlock);
    assert_error(
        IllustrationTurn::begin(&mut agent, 0, focus(), generate()),
        ErrorKind::WouldBlock,
    );
    Ok(())
}

#[test]
fn analysis_replies_only_and_proposals_cannot_upgrade_permissions() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(&dir.path().join("test.sqlite"))?;
    let answer = FakeText(|_| json!({"content":"建议增加留白"}));
    let reply = IllustrationTurn::begin(&mut store, 0, focus(), Intent::Analyze)?.run_text(
        &answer,
        "test",
        "只分析",
        live,
    )?;
    assert!(matches!(reply, TextOutcome::Reply(text) if text == "建议增加留白"));
    let proposal = FakeText(|step| scripted(step, json!({"positive":"unauthorized"})));
    let analysis = IllustrationTurn::begin(&mut store, 0, focus(), Intent::Analyze)?;
    assert_error(
        analysis.run_text(&proposal, "test", "只分析", live),
        ErrorKind::PermissionDenied,
    );
    let attempt = FakeText(|step| scripted(step, json!({"positive":"x","generate":true})));
    let prompt = IllustrationTurn::begin(
        &mut store,
        0,
        focus(),
        Intent::PromptOnly(PromptFields::Both),
    )?;
    assert!(prompt.run_text(&attempt, "test", "只写词", live).is_err());
    assert!(store.events(0)?.is_empty());
    Ok(())
}

#[test]
fn partial_fields_keep_unspecified_text_even_across_empty_negative() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    let mut store = Store::open(&dir.path().join("test.sqlite"))?;
    gui_edit(&mut store, 0, "旧正向");
    let missing = FakeText(|step| scripted(step, json!({"positive":"新正向"})));
    let turn = IllustrationTurn::begin(
        &mut store,
        1,
        focus(),
        Intent::PromptOnly(PromptFields::Both),
    )?;
    turn.run_text(&missing, "test", "润色", live)?;
    assert_eq!(store.prompt_snapshot()?.negative, "保留负向");
    let clear = FakeText(|step| scripted(step, json!({"positive":"忽略","negative":""})));
    let turn = IllustrationTurn::begin(
        &mut store,
        2,
        focus(),
        Intent::PromptOnly(PromptFields::Negative),
    )?;
    turn.run_text(&clear, "test", "只清空负面", live)?;
    let after = store.prompt_snapshot()?;
    assert_eq!(after.positive, "新正向");
    assert!(after.negative.is_empty());
    Ok(())
}

#[test]
fn takeover_during_text_generation_stops_further_calls_and_never_overwrites_gui() -> io::Result<()>
{
    let dir = tempfile::tempdir()?;
    let db = dir.path().join("test.sqlite");
    let mut agent = Store::open(&db)?;
    let gui = std::cell::RefCell::new(Store::open(&db)?);
    let text = FakeText(|step| {
        assert_eq!(step, 2, "must stop before the next tool round");
        gui_edit(&mut gui.borrow_mut(), 0, "用户接管");
        scripted(step, json!({}))
    });
    let turn = IllustrationTurn::begin(
        &mut agent,
        0,
        focus(),
        Intent::PromptOnly(PromptFields::Both),
    )?;
    assert_error(
        turn.run_text(&text, "test", "写词", live),
        ErrorKind::WouldBlock,
    );
    assert_eq!(agent.prompt_snapshot()?.positive, "用户接管");
    assert_eq!(agent.events(0)?.len(), 1);
    Ok(())
}
