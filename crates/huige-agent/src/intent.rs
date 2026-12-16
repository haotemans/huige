//! Trusted host boundary for the illustration editor, not model-callable tools.
//!
//! The host chooses the intent from the user's action, checks permission to use a
//! text provider separately and supplies a live focus (None means stop/takeover).
//! This API never interprets model prose, tool arguments or creativity as permission.
use crate::creation_task::{IllustrationSnapshot, TaskDraft, TaskTarget, run_task};
use huige_core::{
    agent_tools::{PendingPrompt, PromptDraft, PromptTarget},
    prompt_writer::{PromptModel, draft_prompt},
    sync::{Origin, PromptPatch, PromptSnapshot, Store},
};
use huige_provider::ToolProvider;
use std::io::{Error, ErrorKind, Result};

/// IDs come from the trusted host, not paths, API keys or model replies.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Focus {
    pub project_id: String,
    pub session_id: String,
    pub model: PromptModel,
    /// Increment when the selected object, generation settings, workflow,
    /// authorization policy or provider configuration changes (even if changed back).
    pub revision: u64,
}

pub enum PromptFields {
    Positive,
    Negative,
    Both,
}

/// Deliberately not Deserialize. A prompt command is itself permission to write
/// the named fields, never to make an image or send a reference file.
pub enum Intent {
    Analyze,
    PromptOnly(PromptFields),
    GenerateOne { operation_id: String },
}

pub enum TextOutcome {
    Reply(String),
    Updated(PromptSnapshot),
}

fn denied() -> Error {
    Error::new(ErrorKind::PermissionDenied, "本轮没有对应的操作授权")
}

fn stale() -> Error {
    Error::new(ErrorKind::WouldBlock, "创作对象或版本已变更，请重新读取")
}

fn valid_id(value: &str) -> bool {
    !value.trim().is_empty() && value.len() <= 256 && !value.chars().any(char::is_control)
}

fn current(store: &Store, expected_version: i64) -> Result<PromptSnapshot> {
    let snapshot = store.prompt_snapshot()?;
    if snapshot.version != expected_version {
        return Err(stale());
    }
    Ok(snapshot)
}

fn write_prompt(
    store: &mut Store,
    snapshot: PromptSnapshot,
    draft: PromptDraft,
    fields: PromptFields,
) -> Result<PromptSnapshot> {
    let target = PromptTarget {
        model: Some(draft.model),
        positive: snapshot.positive,
        negative: snapshot.negative,
    };
    let model = draft.model;
    let pending = PendingPrompt::prepare(draft, target)
        .map_err(|msg| Error::new(ErrorKind::InvalidInput, msg))?;
    let observed = current(store, snapshot.version)?;
    let proposal = pending
        .approve(&PromptTarget {
            model: Some(model),
            positive: observed.positive,
            negative: observed.negative,
        })
        .map_err(|_| stale())?;
    let patch = PromptPatch {
        expected_version: snapshot.version,
        positive: (!matches!(fields, PromptFields::Negative)).then(|| proposal.positive.clone()),
        negative: match fields {
            PromptFields::Positive => None,
            PromptFields::Both => proposal.negative.clone(),
            PromptFields::Negative => Some(proposal.negative.clone().ok_or_else(|| {
                Error::new(
                    ErrorKind::InvalidData,
                    "本轮只修改负面提示词，但未收到负面字段",
                )
            })?),
        },
    };
    store.patch_prompt(patch, Origin::Agent)
}

/// A synchronous, explicit "write prompt" action using the existing offline
/// structured brief formatter. No provider, credential or generation parameter.
/// An omitted or empty negative brief does not clear the editor's negative text.
pub fn apply_local_brief(
    store: &mut Store,
    model: PromptModel,
    expected_version: i64,
    brief: &str,
) -> Result<PromptSnapshot> {
    let snapshot = current(store, expected_version)?;
    let pair =
        draft_prompt(model, brief).map_err(|msg| Error::new(ErrorKind::InvalidInput, msg))?;
    write_prompt(
        store,
        snapshot,
        PromptDraft {
            model,
            positive: pair.positive,
            negative: (!pair.negative.is_empty()).then_some(pair.negative),
        },
        PromptFields::Both,
    )
}

/// Open on the worker's own Store connection. No transaction is held across
/// provider calls, and the database cannot be swapped while a turn is pending.
pub struct IllustrationTurn<'db> {
    store: &'db mut Store,
    before: PromptSnapshot,
    focus: Focus,
    intent: Intent,
}

impl<'db> IllustrationTurn<'db> {
    pub fn begin(
        store: &'db mut Store,
        expected_version: i64,
        focus: Focus,
        intent: Intent,
    ) -> Result<Self> {
        if !valid_id(&focus.project_id)
            || !valid_id(&focus.session_id)
            || matches!(&intent, Intent::GenerateOne { operation_id } if !valid_id(operation_id))
        {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "缺少有效的创作或操作标识",
            ));
        }
        let before = current(store, expected_version)?;
        Ok(Self {
            store,
            before,
            focus,
            intent,
        })
    }

    fn check(&self, live: &impl Fn() -> Option<Focus>) -> Result<()> {
        let focus = live().ok_or_else(|| Error::new(ErrorKind::Interrupted, "已停止创作任务"))?;
        if focus != self.focus || self.store.changed(self.before.version)? {
            return Err(stale());
        }
        Ok(())
    }

    /// Reuse the bounded read → plan → proposal dialogue. This path has no image
    /// dispatcher. A model-authored proposal can never upgrade an analysis turn.
    pub fn run_text(
        self,
        provider: &dyn ToolProvider,
        text_model: &str,
        instruction: &str,
        live: impl Fn() -> Option<Focus>,
    ) -> Result<TextOutcome> {
        if matches!(self.intent, Intent::GenerateOne { .. }) {
            return Err(denied());
        }
        self.check(&live)?;
        let target = IllustrationSnapshot {
            model: match self.focus.model {
                PromptModel::Anima => "Anima",
                PromptModel::NovelAi => "NovelAI",
            }
            .into(),
            positive: self.before.positive.clone(),
            negative: self.before.negative.clone(),
        };
        let result = run_task(
            TaskTarget::Illustration(target),
            provider,
            text_model,
            instruction,
            || self.check(&live).is_err(),
        );
        self.check(&live)?;
        match (self.intent, result?.draft) {
            (_, TaskDraft::Reply(text)) => Ok(TextOutcome::Reply(text)),
            (
                Intent::PromptOnly(fields),
                TaskDraft::Illustration {
                    positive, negative, ..
                },
            ) => {
                let prompt = PromptDraft {
                    model: self.focus.model,
                    positive,
                    negative,
                };
                write_prompt(self.store, self.before, prompt, fields).map(TextOutcome::Updated)
            }
            _ => Err(denied()),
        }
    }

    /// A separate, trusted host policy must grant this exact request. The
    /// callback may consume a matching existing entitlement instead of prompting.
    pub fn authorize_image(
        self,
        live: &impl Fn() -> Option<Focus>,
        grant: impl FnOnce(&GenerationInput<'_>) -> bool,
    ) -> Result<ImagePermit<'db>> {
        let Intent::GenerateOne { operation_id } = &self.intent else {
            return Err(denied());
        };
        self.check(live)?;
        if self.before.positive.trim().is_empty() {
            return Err(Error::new(ErrorKind::InvalidInput, "请先填写正向提示词"));
        }
        let permit = ImagePermit {
            operation_id: operation_id.clone(),
            turn: self,
        };
        if !grant(&permit.input()) {
            return Err(denied());
        }
        Ok(permit)
    }
}

pub struct GenerationInput<'a> {
    pub operation_id: &'a str,
    pub focus: &'a Focus,
    pub prompt_version: i64,
    pub positive: &'a str,
    pub negative: &'a str,
}

/// Non-cloneable, non-serializable and consumed even on error. This is a
/// one-dispatch gate, not a persistent queue or a remote cancellation protocol.
pub struct ImagePermit<'db> {
    operation_id: String,
    turn: IllustrationTurn<'db>,
}

impl ImagePermit<'_> {
    fn input(&self) -> GenerationInput<'_> {
        GenerationInput {
            operation_id: &self.operation_id,
            focus: &self.turn.focus,
            prompt_version: self.turn.before.version,
            positive: &self.turn.before.positive,
            negative: &self.turn.before.negative,
        }
    }

    /// The queue must revalidate before any delayed send, own durable dedup by
    /// operation_id, and never retry an uncertain provider outcome automatically.
    pub fn dispatch<T>(
        self,
        live: &impl Fn() -> Option<Focus>,
        enqueue: impl FnOnce(GenerationInput<'_>) -> Result<T>,
    ) -> Result<T> {
        self.turn.check(live)?;
        enqueue(self.input())
    }
}
