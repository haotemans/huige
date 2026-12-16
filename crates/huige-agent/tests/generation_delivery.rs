//! Offline integration harness only. Neither the fixture quote nor the
//! synthetic dispatch receipt is a real provider response or a saved image.
use huige_agent::intent::{Focus, IllustrationTurn, Intent, apply_local_brief};
use huige_core::{
    model::{
        Backend, Capability, Cost, CostUnit, ModelAdapter, ModelDescriptor, Output, Registry,
        Request,
    },
    prompt_writer::PromptModel,
    sync::{Origin, PromptPatch, Store, generation::*},
};

const FREE_FIXTURE: Cost = Cost {
    unit: CostUnit::UsdMicros,
    amount: 0,
};
struct OfflineQuote(ModelDescriptor);
impl ModelAdapter for OfflineQuote {
    fn descriptor(&self) -> &ModelDescriptor {
        &self.0
    }
    fn unit_cost(&self) -> Option<Cost> {
        Some(FREE_FIXTURE)
    }
    fn generate(&self, _: &Request) -> Result<Output, String> {
        panic!("the old positive-only provider request would drop negative input")
    }
}

#[test]
fn manual_edits_reach_one_authorized_delivery_and_survive_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("studio.sqlite");
    let mut gui = Store::open(&path).unwrap();
    let mut turn_db = Store::open(&path).unwrap();
    let mut queue = Store::open(&path).unwrap();
    let focus = Focus {
        project_id: "P".into(),
        session_id: "S".into(),
        model: PromptModel::Anima,
        revision: 7,
    };
    let live = || Some(focus.clone());
    let draft = apply_local_brief(&mut turn_db, focus.model, 0, "主体：rain\n负面：blur").unwrap();
    assert_eq!(gui.prompt_snapshot().unwrap(), draft);
    assert!(queue.generation_changes("P", "S", 0).unwrap().is_empty());
    let manual = gui
        .patch_prompt(
            PromptPatch {
                expected_version: draft.version,
                positive: Some("rain, bridge".into()),
                negative: None,
            },
            Origin::Gui,
        )
        .unwrap();
    assert_eq!(manual.negative, "blur");
    let mut registry = Registry::default();
    let backend = Backend::RustNative;
    let model = "offline-quote-fixture";
    registry
        .register(Box::new(OfflineQuote(ModelDescriptor {
            id: model.into(),
            backend,
            capabilities: vec![Capability::TextToImage],
        })))
        .unwrap();
    let quote = || {
        registry
            .quote(model, backend, &[Capability::TextToImage], 1)
            .unwrap()
            .unwrap()
    };
    let turn = IllustrationTurn::begin(
        &mut turn_db,
        manual.version,
        focus.clone(),
        Intent::GenerateOne {
            operation_id: "op-1".into(),
        },
    )
    .unwrap();
    let permit = turn
        .authorize_image(&live, |input| {
            input.focus == &focus
                && input.positive == manual.positive
                && input.negative == manual.negative
        })
        .unwrap();
    let intent = permit
        .dispatch(&live, |input| {
            let order = GenerationIntent {
                key: GenerationKey {
                    project_id: input.focus.project_id.clone(),
                    session_id: input.focus.session_id.clone(),
                    operation_id: input.operation_id.into(),
                },
                focus_revision: input.focus.revision,
                prompt_version: input.prompt_version,
                positive: input.positive.into(),
                negative: input.negative.into(),
                prompt_model: input.focus.model,
                model_id: model.into(),
                backend,
                quote: quote(),
                credit_pool: None,
            };
            let status = queue.queue_generation(&order, FREE_FIXTURE, Origin::Agent)?;
            assert_eq!(status.phase, GenerationPhase::Queued);
            Ok(order)
        })
        .unwrap();
    let status = queue
        .dispatch_generation(
            &intent.key,
            Origin::Agent,
            |stored| {
                (stored == &intent
                    && stored.focus_revision == focus.revision
                    && stored.quote == quote())
                .then_some(FREE_FIXTURE)
            },
            |request| {
                assert_eq!(request.positive, manual.positive);
                assert_eq!(request.negative, manual.negative);
                Delivery::Succeeded {
                    output_id: "test-asset".into(),
                    charged: FREE_FIXTURE,
                }
            },
        )
        .unwrap();
    assert_eq!(status.phase, GenerationPhase::Succeeded);
    drop((gui, turn_db, queue));
    let reopened = Store::open(&path).unwrap();
    assert_eq!(reopened.generation(&intent.key).unwrap().1, status);
    assert_eq!(reopened.prompt_snapshot().unwrap(), manual);
    assert_eq!(reopened.generation_changes("P", "S", 0).unwrap().len(), 3);
}
