//! Offline editor inspection only. No images, adapters or local profile needed.
use huige_core::{
    artist_presets::Version,
    model::Capability,
    novelai_reference::{Kind, Precise, inspect},
};

fn main() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let version = match args.next().as_deref() {
        Some("4.5") => Version::V45,
        Some("5") => Version::V5,
        _ => return Err("版本应为 4.5 或 5".into()),
    };
    let operation = match args.next().as_deref() {
        Some("text") => Capability::TextToImage,
        Some("inpaint") => Capability::Inpaint,
        _ => return Err("操作应为 text 或 inpaint".into()),
    };
    let mut refs = Vec::new();
    let mut vibes = 0;
    for arg in args {
        let kind = match arg.as_str() {
            "character" => Kind::Character,
            "style" => Kind::Style,
            "both" => Kind::CharacterAndStyle,
            "outfit" => Kind::Outfit,
            "vibe" => {
                vibes += 1;
                continue;
            }
            _ => return Err("类型应为 character、style、both、outfit 或 vibe".into()),
        };
        refs.push(Precise { kind, fidelity: None, prefer_same_outfit: None });
    }
    let result = inspect(version, operation, &refs, vibes).map_err(|e| e.to_string())?;
    println!("离线参考设置预检通过；未核验 API，未上传、未生成。");
    if result.blends_characters {
        println!("多张角色参考会混合角色特征，不能逐人绑定。");
    }
    Ok(())
}
