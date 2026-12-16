//! Isolated offline test double. There is no adapter lookup, endpoint, credential,
//! free-form path, external file input or real model call on this route.
use super::{Card, Error, ErrorKind, Origin, Workspace, io, profile, revision, shelf};
use huige_agent::intent::{Focus, IllustrationTurn, Intent};
use huige_core::{
    gallery::{Gallery, GalleryKind},
    model::{Backend, Cost, CostUnit},
    sync::generation::{Delivery, GenerationIntent, GenerationKey, GenerationPhase},
};
use std::path::Path;

const PROJECT: &str = "offline-sample";
const SESSION: &str = "chart";
const FREE: Cost = Cost {
    unit: CostUnit::UsdMicros,
    amount: 0,
};

// A diagnostic swatch, NOT an illustration. The two colours depend on the
// positive and negative text respectively. Never render prompt text into PNG.
fn colour(text: &str) -> image::Rgb<u8> {
    let mut channels = [89u8, 68, 159];
    for (i, byte) in text.bytes().enumerate() {
        let c = &mut channels[i % 3];
        *c = c.wrapping_mul(31).wrapping_add(byte);
    }
    image::Rgb(channels.map(|c| 50 + c % 164))
}

fn chart(root: &Path, request: &GenerationIntent) -> io::Result<String> {
    let positive = colour(&request.positive);
    let negative = colour(&request.negative);
    let image = image::RgbImage::from_fn(320, 192, |x, y| {
        if y >= 160 {
            let shade = (x / 40 * 32 + 16) as u8;
            image::Rgb([shade; 3])
        } else if x < 192 {
            positive
        } else {
            negative
        }
    });
    let staging = tempfile::tempdir_in(root)?;
    let path = staging
        .path()
        .join(format!("测试色卡-v{}.png", request.prompt_version));
    image.save(&path).map_err(Error::other)?;
    let item = Gallery::new(root.to_owned())
        .import(GalleryKind::Output, &path)
        .map_err(Error::other)?;
    item.original
        .parent()
        .and_then(Path::file_name)
        .and_then(|s| s.to_str())
        .map(str::to_owned)
        .ok_or_else(|| Error::other("测试图标识不可用"))
}

impl Workspace {
    pub(super) fn sample_chart(&mut self, expected: &str, model: &str) -> io::Result<Card> {
        // Check before opening any real store. The normal Studio cannot generate a
        // fixture, not even if the UI sends a sample command directly.
        let root = self
            .scratch
            .as_ref()
            .ok_or_else(|| Error::new(ErrorKind::PermissionDenied, "仅限隔离测试项目"))?
            .path()
            .to_owned();
        let version = revision(expected)?;
        let focus = Focus {
            project_id: PROJECT.into(),
            session_id: SESSION.into(),
            model: profile(model)?,
            revision: 0, // single fixed fixture, no mutable backend or settings
        };
        // The sample makes at most one chart per revision/profile. Repeated
        // requests read the same receipt. Not a dedup rule for real generations.
        let operation_id = format!("chart-{model}-{version}");
        let live = || Some(focus.clone());
        let db = self.store()?;
        let turn = IllustrationTurn::begin(
            db,
            version,
            focus.clone(),
            Intent::GenerateOne {
                operation_id: operation_id.clone(),
            },
        )?;
        let permit = turn.authorize_image(&live, |i| {
            i.prompt_version == version && i.focus == &focus && i.operation_id == operation_id
        })?;
        let order = permit.dispatch(&live, |i| {
            Ok(GenerationIntent {
                key: GenerationKey {
                    project_id: i.focus.project_id.clone(),
                    session_id: i.focus.session_id.clone(),
                    operation_id: i.operation_id.into(),
                },
                focus_revision: i.focus.revision,
                prompt_version: i.prompt_version,
                positive: i.positive.into(),
                negative: i.negative.into(),
                prompt_model: i.focus.model,
                model_id: "fixture-png-v1".into(),
                backend: Backend::RustNative,
                quote: FREE,
                credit_pool: None,
            })
        })?;

        db.queue_generation(&order, FREE, Origin::Gui)?;
        let status = db.dispatch_generation(
            &order.key,
            Origin::Gui,
            |stored| (stored == &order).then_some(FREE),
            |request| match chart(&root, request) {
                Ok(output_id) => Delivery::Succeeded {
                    output_id,
                    charged: FREE,
                },
                Err(_) => Delivery::NotSent,
            },
        )?;
        if status.phase != GenerationPhase::Succeeded || status.charged != Some(FREE) {
            return Err(Error::other("测试任务未确认成功，未自动重试"));
        }
        let id = status
            .output_id
            .ok_or_else(|| Error::other("测试回执无输出"))?;
        let item = Gallery::new(root)
            .list(GalleryKind::Output)
            .map_err(Error::other)?
            .items
            .into_iter()
            .find(|item| {
                item.original
                    .parent()
                    .and_then(Path::file_name)
                    .is_some_and(|name| name == id.as_str())
            })
            .ok_or_else(|| Error::other("测试图已不可用"))?;
        let thumbnail =
            shelf::thumbnail(&item.thumbnail).ok_or_else(|| Error::other("测试预览不可用"))?;
        Ok(Card {
            title: format!("离线测试色卡 · v{version}"),
            detail: item.name,
            thumbnail: Some(thumbnail),
        })
    }
}
