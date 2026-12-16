//! No provider, model or account is contacted. Rates are synthetic test values.
use huige_core::model::{
    Backend::{self, CloudApi, ComfyUi, RustNative},
    Capability::{self, ArtistTags, Inpaint, MultiReference, TextToImage},
    Cost, CostUnit, ModelAdapter, ModelDescriptor, ModelError, Output, Registry, Request,
};
use serde_json::json;

struct OfflineFixture {
    descriptor: ModelDescriptor,
    cost: Option<Cost>,
}

impl ModelAdapter for OfflineFixture {
    fn descriptor(&self) -> &ModelDescriptor {
        &self.descriptor
    }

    fn unit_cost(&self) -> Option<Cost> {
        self.cost
    }

    fn generate(&self, _: &Request) -> Result<Output, String> {
        panic!("discovery and quoting must not generate")
    }
}

fn fixture(
    id: &str,
    backend: Backend,
    capabilities: &[Capability],
    cost: Option<Cost>,
) -> Box<dyn ModelAdapter> {
    Box::new(OfflineFixture {
        descriptor: ModelDescriptor {
            id: id.to_owned(),
            backend,
            capabilities: capabilities.to_vec(),
        },
        cost,
    })
}

#[test]
fn defaults_are_empty_and_prompt_syntax_is_not_an_adapter() {
    let registry = Registry::default();
    assert_eq!(registry.descriptors().count(), 0);
    assert_eq!(
        registry.quote("anima", ComfyUi, &[TextToImage], 1),
        Err(ModelError::UnknownRoute)
    );
}

#[test]
fn invalid_or_duplicate_registration_does_not_replace_an_adapter() {
    let mut registry = Registry::default();
    for bad in ["", " leading", "trailing ", "id\nline", &"x".repeat(257)] {
        assert!(
            registry
                .register(fixture(bad, RustNative, &[TextToImage], None))
                .is_err()
        );
        assert_eq!(
            registry.quote(bad, RustNative, &[TextToImage], 1),
            Err(ModelError::InvalidId)
        );
    }
    for caps in [&[][..], &[TextToImage, TextToImage]] {
        assert!(
            registry
                .register(fixture("offline", RustNative, caps, None))
                .is_err()
        );
    }
    registry
        .register(fixture(
            "offline",
            RustNative,
            &[TextToImage, ArtistTags],
            None,
        ))
        .unwrap();
    assert_eq!(
        registry.register(fixture("offline", RustNative, &[Inpaint], None)),
        Err("duplicate model/backend")
    );
    assert_eq!(registry.descriptors().count(), 1);
    assert_eq!(
        serde_json::to_value(registry.descriptors().next().unwrap()).unwrap(),
        json!({"id":"offline","backend":"rust_native","capabilities":["text_to_image","artist_tags"]})
    );
}

#[test]
fn no_backend_fallback_or_partial_capability_match() {
    let mut registry = Registry::default();
    registry
        .register(fixture("fixture", CloudApi, &[TextToImage], None))
        .unwrap();
    registry
        .register(fixture(
            "fixture",
            ComfyUi,
            &[TextToImage, MultiReference],
            None,
        ))
        .unwrap();
    let required = [TextToImage, MultiReference];
    assert_eq!(
        registry.quote("fixture", RustNative, &required, 1),
        Err(ModelError::UnknownRoute)
    );
    assert_eq!(
        registry.quote("fixture", CloudApi, &required, 1),
        Err(ModelError::Unsupported(MultiReference))
    );
    assert_eq!(
        registry
            .resolve("fixture", ComfyUi, &required)
            .unwrap()
            .descriptor()
            .backend,
        ComfyUi
    );
    assert_eq!(
        registry.quote("fixture", ComfyUi, &[MultiReference], 1),
        Err(ModelError::MissingOperation)
    );
    assert_eq!(
        registry.quote("fixture", ComfyUi, &[], 1),
        Err(ModelError::MissingOperation)
    );
}

#[test]
fn unknown_free_and_per_output_costs_stay_distinct() {
    let mut registry = Registry::default();
    for (id, rate) in [
        ("unknown", None),
        (
            "free",
            Some(Cost {
                unit: CostUnit::UsdMicros,
                amount: 0,
            }),
        ),
        (
            "credits",
            Some(Cost {
                unit: CostUnit::ProviderCredits,
                amount: 7,
            }),
        ),
        (
            "overflow",
            Some(Cost {
                unit: CostUnit::UsdMicros,
                amount: u64::MAX,
            }),
        ),
    ] {
        registry
            .register(fixture(id, RustNative, &[TextToImage], rate))
            .unwrap();
    }
    let quote = |id, count| registry.quote(id, RustNative, &[TextToImage], count);
    assert_eq!(quote("unknown", 0), Err(ModelError::InvalidQuantity));
    assert_eq!(quote("unknown", 2), Ok(None));
    assert_eq!(
        quote("free", 2),
        Ok(Some(Cost {
            unit: CostUnit::UsdMicros,
            amount: 0
        }))
    );
    let reserved = quote("credits", 3).unwrap().unwrap();
    assert_eq!(
        reserved,
        Cost {
            unit: CostUnit::ProviderCredits,
            amount: 21
        }
    );
    assert_eq!(
        serde_json::to_value(reserved).unwrap(),
        json!({"unit":"provider_credits", "amount":21})
    );
    assert_eq!(quote("overflow", 1).unwrap().unwrap().amount, u64::MAX);
    assert_eq!(quote("overflow", 2), Err(ModelError::CostOverflow));
}

#[test]
fn invalid_wire_amounts_cannot_enter_a_budget() {
    for invalid in [
        json!({"unit":"usd_micros","amount":-1}),
        json!({"unit":"usd_micros","amount":0.5}),
        json!({"unit":"unknown","amount":0}),
        json!({"unit":"provider_credits","amount":1,"unused":true}),
    ] {
        assert!(serde_json::from_value::<Cost>(invalid).is_err());
    }
}
