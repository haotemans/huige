//! A narrow, local-only Native Shell adapter. No paths, origin flags, SQL,
//! credentials, provider URLs, paid adapters or generic command dispatch.
use std::{
    io::{self, Error, ErrorKind},
    sync::{Arc, Mutex},
};

use huige_agent::intent::apply_local_brief;
use huige_core::{
    prompt_writer::PromptModel,
    sync::{Origin, PromptPatch, PromptSnapshot, Store},
};
use nsh_core::prelude::*;

mod sample;
mod shelf;
use shelf::{Card, Shelf};

#[native_module("huige-native")]
fn native(registry: &mut Registry) {
    registry.class::<Studio>();
}

// JS numbers cannot represent the full SQLite INTEGER range.
fn revision(value: &str) -> io::Result<i64> {
    value
        .parse::<i64>()
        .ok()
        .filter(|n| *n >= 0 && n.to_string() == value)
        .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "无效的版本号"))
}

#[derive(Debug, Clone, PartialEq, JsObject)]
pub struct Draft {
    pub version: String,
    pub positive: String,
    pub negative: String,
    pub undo_version: Option<String>,
}

impl From<PromptSnapshot> for Draft {
    fn from(value: PromptSnapshot) -> Self {
        Self {
            version: value.version.to_string(),
            positive: value.positive,
            negative: value.negative,
            undo_version: value.undo_version.map(|n| n.to_string()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, JsObject)]
pub struct Edit {
    pub expected_version: String,
    pub positive: Option<String>,
    pub negative: Option<String>,
}

#[derive(Debug, Clone, PartialEq, JsObject)]
pub struct Delta {
    pub snapshot: Draft,
    pub next_version: String,
    pub has_more: bool,
    pub reset: bool,
    /// Origin of the last prompt edit on this event page, not of other edits.
    pub origin: Option<String>,
}

#[derive(Default)]
struct Workspace {
    db: Option<Store>,
    // Tests opt into an isolated, disposable studio; JS can never choose a path.
    scratch: Option<tempfile::TempDir>,
}

impl Workspace {
    fn store(&mut self) -> io::Result<&mut Store> {
        if self.db.is_none() {
            self.db = Some(match &self.scratch {
                Some(tmp) => Store::open(&tmp.path().join("projects/storyboard.sqlite"))?,
                None => Store::local()?,
            });
        }
        self.db.as_mut().ok_or_else(|| Error::other("工作区未打开"))
    }

    fn snapshot(&mut self) -> io::Result<Draft> {
        self.store()?.prompt_snapshot().map(Into::into)
    }

    fn changes(&mut self, after: &str) -> io::Result<Option<Delta>> {
        let after = revision(after)?;
        let db = self.store()?;
        // Keep idle polls to the indexed version query.
        if !db.changed(after)? {
            return Ok(None);
        }
        let page = db.prompt_changes(after)?;
        Ok(Some(Delta {
            snapshot: page.snapshot.into(),
            next_version: page.next_version.to_string(),
            has_more: page.has_more,
            reset: page.reset,
            origin: page.events.last().map(|event| {
                match event.origin {
                    Origin::Gui => "gui",
                    Origin::Cli => "cli",
                    Origin::Agent => "agent",
                }
                .to_owned()
            }),
        }))
    }

    fn patch(&mut self, edit: Edit) -> io::Result<Draft> {
        self.store()?
            .patch_prompt(
                PromptPatch {
                    expected_version: revision(&edit.expected_version)?,
                    positive: edit.positive,
                    negative: edit.negative,
                },
                Origin::Gui,
            )
            .map(Into::into)
    }

    fn undo(&mut self, expected: &str, target: &str) -> io::Result<Draft> {
        self.store()?
            .undo_prompt(revision(expected)?, revision(target)?, Origin::Gui)
            .map(Into::into)
    }

    fn write_brief(&mut self, expected: &str, model: &str, brief: &str) -> io::Result<Draft> {
        apply_local_brief(self.store()?, profile(model)?, revision(expected)?, brief)
            .map(Into::into)
    }
}

fn profile(model: &str) -> io::Result<PromptModel> {
    match model {
        "novelai" => Ok(PromptModel::NovelAi),
        "anima" => Ok(PromptModel::Anima),
        _ => Err(Error::new(ErrorKind::InvalidInput, "未知的写词格式")),
    }
}

fn message(err: Error) -> String {
    match err.kind() {
        ErrorKind::WouldBlock => "版本已变更，请核对后重试".into(),
        ErrorKind::InvalidInput => err.to_string(),
        _ => "本地工作区读写失败，请检查文件权限和可用空间".into(),
    }
}

/// A single portable/local Core connection. All work executes off the UI thread.
#[class]
#[derive(Default)]
pub struct Studio {
    workspace: Arc<Mutex<Workspace>>,
}

async fn run<T: Send + 'static>(
    this: Instance<Studio>,
    f: impl FnOnce(&mut Workspace) -> io::Result<T> + Send + 'static,
) -> Result<T, String> {
    let workspace = this.with(|studio| studio.workspace.clone());
    blocking(move || {
        let mut workspace = workspace
            .lock()
            .map_err(|_| String::from("请重新打开工作区"))?;
        f(&mut workspace).map_err(message)
    })
    .await
    .map_err(|_| String::from("工作区任务中断"))?
}

#[class]
impl Studio {
    /// Connect lazily to the same local data root as the desktop and CLI.
    pub fn new() -> Self {
        Self::default()
    }

    /// Empty disposable database for the test host. Never opens the user's profile.
    pub fn scratch() -> Result<Studio, String> {
        Ok(Self {
            workspace: Arc::new(Mutex::new(Workspace {
                db: None,
                scratch: Some(tempfile::tempdir().map_err(message)?),
            })),
        })
    }

    /// Only the host environment can opt the app into a disposable sample.
    pub fn offline_sample_enabled() -> bool {
        std::env::var_os("HUIGE_OFFLINE_SAMPLE").is_some_and(|value| value == "1")
    }

    /// Explicit test chart, only on an isolated scratch studio. No model runs.
    pub async fn sample_chart(
        this: Instance<Self>,
        expected: String,
        model: String,
    ) -> Result<Card, String> {
        run(this, move |ws| ws.sample_chart(&expected, &model)).await
    }

    /// Current prompt and opaque global revision, without unrelated project data.
    pub async fn snapshot(this: Instance<Self>) -> Result<Draft, String> {
        run(this, Workspace::snapshot).await
    }

    /// Poll after a decimal cursor. Null means no committed change.
    pub async fn changes(this: Instance<Self>, after: String) -> Result<Option<Delta>, String> {
        run(this, move |ws| ws.changes(&after)).await
    }

    /// Compare-and-set manual edits. An absent field is not changed.
    pub async fn patch(this: Instance<Self>, edit: Edit) -> Result<Draft, String> {
        run(this, move |ws| ws.patch(edit)).await
    }

    /// Undo exactly the top prompt change, refusing stale or unrelated targets.
    pub async fn undo(
        this: Instance<Self>,
        expected: String,
        target: String,
    ) -> Result<Draft, String> {
        run(this, move |ws| ws.undo(&expected, &target)).await
    }

    /// Offline structured brief only. This method cannot submit an image job.
    pub async fn write_brief(
        this: Instance<Self>,
        expected: String,
        model: String,
        brief: String,
    ) -> Result<Draft, String> {
        run(this, move |ws| ws.write_brief(&expected, &model, &brief)).await
    }

    /// Read a page of storyboard, artist-presets or gallery metadata.
    pub async fn shelf(
        this: Instance<Self>,
        section: String,
        search: String,
        offset: u32,
    ) -> Result<Shelf, String> {
        run(this, move |ws| ws.shelf(&section, &search, offset as usize)).await
    }
}

#[cfg(test)]
mod tests;
