use huige_core::{
    artist_presets::Version::{V5, V45},
    model::{
        Backend,
        Capability::{self, Inpaint, MultiReference, TextToImage},
        ModelAdapter, ModelDescriptor, ModelError, Output, Registry, Request,
    },
    novelai_reference::{
        Controls,
        Kind::{self, *},
        Precise,
        ReferenceError::*,
        controls, inspect, inspect_registered,
    },
};

fn reference(kind: Kind) -> Precise {
    Precise { kind, fidelity: None, prefer_same_outfit: None }
}

#[test]
fn model_changes_require_users_to_clear_stale_fields() {
    let mut item = reference(CharacterAndStyle);
    assert_eq!(controls(V45, item.kind), Some(Controls::Fidelity));
    for value in [0.0, 0.25, 1.0] {
        item.fidelity = Some(value);
        assert!(inspect(V45, Inpaint, &[item], 0).is_ok());
        assert_eq!(inspect(V5, TextToImage, &[reference(Style), item], 0), Err(UnsupportedFidelity(2)));
    }
    for value in [-0.1, 1.01, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        item.fidelity = Some(value);
        assert_eq!(inspect(V45, TextToImage, &[item], 0), Err(InvalidFidelity(1)));
    }
}

#[test]
fn outfit_controls_follow_the_selected_reference_not_only_the_model() {
    assert_eq!(controls(V45, Outfit), None);
    assert_eq!(inspect(V45, TextToImage, &[reference(Outfit)], 0), Err(UnsupportedReference(1)));
    for kind in [Character, CharacterAndStyle, Outfit, Style] {
        let supported = matches!(kind, Character | CharacterAndStyle);
        let initial = kind == CharacterAndStyle;
        assert_eq!(
            controls(V5, kind),
            Some(if supported { Controls::PreferSameOutfit { initial } } else { Controls::StrengthOnly })
        );
        assert!(inspect(V5, TextToImage, &[reference(kind)], 0).is_ok());
        let item = Precise { prefer_same_outfit: Some(false), ..reference(kind) };
        let result = inspect(V5, TextToImage, &[item], 0);
        if supported {
            assert!(result.is_ok());
            assert_eq!(inspect(V45, TextToImage, &[item], 0), Err(UnsupportedOutfitPreference(1)));
        } else {
            assert_eq!(result, Err(UnsupportedOutfitPreference(1)));
        }
    }
}

#[test]
fn no_cross_mode_fallback_or_unverified_combinations() {
    let refs = [reference(Style)];
    assert_eq!(inspect(V5, Inpaint, &refs, 0), Err(PreciseInpaintRequiresV45));
    assert!(inspect(V45, Inpaint, &refs, 0).is_ok());
    for version in [V45, V5] {
        assert_eq!(inspect(version, TextToImage, &[], 0), Err(NoSelection));
        assert_eq!(inspect(version, TextToImage, &refs, 1), Err(MixedModes));
        assert!(inspect(version, TextToImage, &[], 16).is_ok());
        assert_eq!(inspect(version, TextToImage, &[], 17), Err(TooManyVibes));
        assert_eq!(inspect(version, Inpaint, &[], 1), Err(UnverifiedCombination));
        for op in [Capability::ImageToImage, Capability::ArtistTags, MultiReference] {
            assert_eq!(inspect(version, op, &refs, 0), Err(UnverifiedCombination));
        }
    }
}

#[test]
fn multiple_characters_warn_but_are_not_dropped() {
    let mut refs = vec![reference(Style); 20];
    refs.push(reference(Character));
    assert!(!inspect(V5, TextToImage, &refs, 0).unwrap().blends_characters);
    refs.push(reference(CharacterAndStyle));
    assert!(inspect(V5, TextToImage, &refs, 0).unwrap().blends_characters);
}

struct Offline(ModelDescriptor);
impl ModelAdapter for Offline {
    fn descriptor(&self) -> &ModelDescriptor {
        &self.0
    }
    fn unit_cost(&self) -> Option<huige_core::model::Cost> {
        panic!("no price check")
    }
    fn generate(&self, _: &Request) -> Result<Output, String> {
        panic!("no provider call")
    }
}
fn register(registry: &mut Registry, id: &str, backend: Backend, caps: &[Capability]) {
    registry
        .register(Box::new(Offline(ModelDescriptor { id: id.into(), backend, capabilities: caps.to_vec() })))
        .unwrap();
}

#[test]
fn product_support_is_not_an_installed_adapter_or_an_automatic_fallback() {
    let mut registry = Registry::default();
    let id = "NovelAI Diffusion V5 Full";
    let check = |registry: &Registry, id: &str| {
        inspect_registered(registry, id, TextToImage, &[reference(Outfit)], 0)
    };
    assert_eq!(check(&registry, id), Err(Route(ModelError::UnknownRoute)));
    register(&mut registry, id, Backend::ComfyUi, &[TextToImage, MultiReference]);
    assert_eq!(check(&registry, id), Err(Route(ModelError::UnknownRoute)));
    register(&mut registry, id, Backend::CloudApi, &[TextToImage]);
    assert_eq!(check(&registry, id), Err(Route(ModelError::Unsupported(MultiReference))));
    for unknown in ["NovelAI", "NovelAI Diffusion V5 Full ", "Anima", "5"] {
        assert_eq!(check(&registry, unknown), Err(UnverifiedCombination));
    }
}

#[test]
fn registered_catalog_name_determines_settings_even_with_the_same_generic_flags() {
    let mut registry = Registry::default();
    for line in ["Full", "Curated"] {
        let v45 = format!("NovelAI Diffusion V4.5 {line}");
        let v5 = format!("NovelAI Diffusion V5 {line}");
        for id in [&v45, &v5] {
            register(&mut registry, id, Backend::CloudApi, &[TextToImage, MultiReference]);
        }
        let refs = [reference(Outfit)];
        assert_eq!(inspect_registered(&registry, &v45, TextToImage, &refs, 0), Err(UnsupportedReference(1)));
        assert_eq!(inspect_registered(&registry, &v5, TextToImage, &refs, 0).unwrap().version, V5);
        assert_eq!(
            inspect_registered(&registry, &v45, Inpaint, &[reference(Style)], 0),
            Err(Route(ModelError::Unsupported(Inpaint)))
        );
    }
}
