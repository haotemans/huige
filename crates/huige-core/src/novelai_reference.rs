//! Offline NovelAI reference settings. No asset, network, tariff or permission input.
//! Product documentation and the narrower local contract: docs/huige32/novelai-reference.md.
use crate::{
    artist_presets::Version,
    model::{Backend, Capability, ModelError, Registry},
};
use std::fmt;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Character,
    Style,
    CharacterAndStyle,
    Outfit,
}

/// Only the version-dependent options. Strength is not validated here.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Precise {
    pub kind: Kind,
    pub fidelity: Option<f32>,
    pub prefer_same_outfit: Option<bool>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Controls {
    Fidelity,
    PreferSameOutfit { initial: bool },
    StrengthOnly,
}

/// None means the reference type itself isn't supported in this version.
pub fn controls(version: Version, kind: Kind) -> Option<Controls> {
    match (version, kind) {
        (Version::V45, Kind::Outfit) => None,
        (Version::V45, _) => Some(Controls::Fidelity),
        (Version::V5, Kind::Character | Kind::CharacterAndStyle) => {
            Some(Controls::PreferSameOutfit { initial: kind == Kind::CharacterAndStyle })
        }
        (Version::V5, Kind::Style | Kind::Outfit) => Some(Controls::StrengthOnly),
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReferenceError {
    NoSelection,
    MixedModes,
    TooManyVibes,
    PreciseInpaintRequiresV45,
    UnverifiedCombination,
    UnsupportedReference(usize),
    UnsupportedFidelity(usize),
    InvalidFidelity(usize),
    UnsupportedOutfitPreference(usize),
    Route(ModelError),
}

impl fmt::Display for ReferenceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSelection => f.write_str("尚未选用参考图"),
            Self::MixedModes => f.write_str("精确参考与 Vibe Transfer 不能同时使用"),
            Self::TooManyVibes => f.write_str("一次最多使用 16 个 Vibe"),
            Self::PreciseInpaintRequiresV45 => f.write_str("精确参考与局部重绘组合仅适用于 V4.5"),
            Self::UnverifiedCombination => f.write_str("尚未核验此模型或操作与参考设置的组合"),
            Self::UnsupportedReference(n) => write!(f, "第 {n} 张参考图的类型不适用于此版本"),
            Self::UnsupportedFidelity(n) => write!(f, "第 {n} 张参考图的保真度设置仅适用于 V4.5"),
            Self::InvalidFidelity(n) => write!(f, "第 {n} 张参考图的保真度需在 0 到 1 之间"),
            Self::UnsupportedOutfitPreference(n) => write!(f, "第 {n} 张参考图不能指定保持服装"),
            Self::Route(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for ReferenceError {}

/// An advisory summary, not a validated provider request or a generation permit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Advice {
    pub version: Version,
    pub blends_characters: bool,
}

/// Count only enabled references. One-based errors let the editor highlight
/// the conflicting item rather than silently dropping settings on model changes.
pub fn inspect(
    version: Version,
    operation: Capability,
    precise: &[Precise],
    vibe_count: usize,
) -> Result<Advice, ReferenceError> {
    use ReferenceError::*;
    match (precise.is_empty(), vibe_count) {
        (true, 0) => return Err(NoSelection),
        (false, 1..) => return Err(MixedModes),
        (true, 17..) => return Err(TooManyVibes),
        _ => {}
    }
    match operation {
        Capability::TextToImage => {}
        Capability::Inpaint if !precise.is_empty() => {
            if version != Version::V45 {
                return Err(PreciseInpaintRequiresV45);
            }
        }
        _ => return Err(UnverifiedCombination),
    }
    let mut characters = 0;
    for (index, item) in precise.iter().enumerate() {
        let n = index + 1;
        let options = controls(version, item.kind).ok_or(UnsupportedReference(n))?;
        if let Some(fidelity) = item.fidelity {
            if options != Controls::Fidelity {
                return Err(UnsupportedFidelity(n));
            }
            if !(0.0..=1.0).contains(&fidelity) {
                return Err(InvalidFidelity(n));
            }
        }
        if item.prefer_same_outfit.is_some() && !matches!(options, Controls::PreferSameOutfit { .. }) {
            return Err(UnsupportedOutfitPreference(n));
        }
        if matches!(item.kind, Kind::Character | Kind::CharacterAndStyle) {
            characters += 1;
        }
    }
    Ok(Advice { version, blends_characters: characters > 1 })
}

/// Check the host's specific route too. Only exact local catalog names, never
/// guessed wire IDs or a version inferred from a prompt/artist preset. The
/// generic registry has no single-reference flag, so fail closed without
/// MultiReference even for one input. This does not establish API availability.
pub fn inspect_registered(
    registry: &Registry,
    local_id: &str,
    operation: Capability,
    precise: &[Precise],
    vibe_count: usize,
) -> Result<Advice, ReferenceError> {
    let version = match local_id {
        "NovelAI Diffusion V4.5 Full" | "NovelAI Diffusion V4.5 Curated" => Version::V45,
        "NovelAI Diffusion V5 Full" | "NovelAI Diffusion V5 Curated" => Version::V5,
        _ => return Err(ReferenceError::UnverifiedCombination),
    };
    let advice = inspect(version, operation, precise, vibe_count)?;
    registry
        .resolve(local_id, Backend::CloudApi, &[operation, Capability::MultiReference])
        .map_err(ReferenceError::Route)?;
    Ok(advice)
}
