//! Offline binding for the direct, built-in ComfyUI API text-to-image graph.
//! This module never contacts a server, opens a file, or authorizes execution.
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

type Object = Map<String, Value>;
type Result<T> = std::result::Result<T, MappingError>;

const MAX_NODES: usize = 256;
const MAX_LORAS: usize = 16;
const MAX_TEXT: usize = 65_536;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MappingError {
    InvalidGraph,
    MissingOutput,
    ChooseOutput(Vec<String>),
    MissingNode(String),
    UnsupportedNode(String),
    BadInput(String, &'static str),
    SharedPrompt,
    Cycle,
    Limit,
    StaleMapping,
}

impl std::fmt::Display for MappingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidGraph => f.write_str("请使用 ComfyUI 导出的 API 格式工作流"),
            Self::MissingOutput => f.write_str("找不到 SaveImage 或 PreviewImage 输出节点"),
            Self::ChooseOutput(_) => f.write_str("有多个输出，请先指定输出节点"),
            Self::MissingNode(id) => write!(f, "工作流缺少节点 {id}"),
            Self::UnsupportedNode(id) => write!(f, "节点 {id} 不属于支持的工作流结构"),
            Self::BadInput(id, name) => write!(f, "节点 {id} 的 {name} 参数或连线无效"),
            Self::SharedPrompt => f.write_str("正负提示词共用节点，无法独立修改"),
            Self::Cycle => f.write_str("LoRA 连线形成循环"),
            Self::Limit => f.write_str("工作流超出本地映射限制"),
            Self::StaleMapping => f.write_str("节点映射已失效，请重新确认"),
        }
    }
}

impl std::error::Error for MappingError {}

/// Optional edits. Omitted fields retain their values from the *current* graph.
#[derive(Default)]
pub struct Edits<'a> {
    pub positive: Option<&'a str>,
    pub negative: Option<&'a str>,
    pub seed: Option<u64>,
    pub steps: Option<u32>,
    pub cfg: Option<f64>,
    pub sampler_name: Option<&'a str>,
    pub scheduler: Option<&'a str>,
    pub size: Option<(u32, u32)>,
}

/// Only node identities and wiring. This is not an approval or a model snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mapping {
    output: String,
    preview: bool,
    decode: String,
    sampler: String,
    positive: String,
    negative: String,
    latent: String,
    checkpoint: String,
    // Nearest sampler first. Model and CLIP must traverse the same chain.
    loras: Vec<String>,
}

fn valid_id(id: &str) -> bool {
    (1..=20).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_digit())
}

fn graph(workflow: &Value) -> Result<&Object> {
    let nodes = workflow.as_object().ok_or(MappingError::InvalidGraph)?;
    if nodes.len() > MAX_NODES {
        return Err(MappingError::Limit);
    }
    if nodes.is_empty() || !nodes.keys().all(|id| valid_id(id)) {
        return Err(MappingError::InvalidGraph);
    }
    Ok(nodes)
}

fn node<'a>(nodes: &'a Object, id: &str) -> Result<&'a Value> {
    if !valid_id(id) {
        return Err(MappingError::InvalidGraph);
    }
    nodes.get(id).ok_or_else(|| MappingError::MissingNode(id.to_owned()))
}

fn class(value: &Value) -> Option<&str> {
    value.get("class_type")?.as_str()
}

/// Accept only known inputs. Metadata and disconnected branches are never copied.
fn inputs<'a>(nodes: &'a Object, id: &str, expected: &str, names: &[&'static str]) -> Result<&'a Object> {
    let value = node(nodes, id)?;
    if class(value) != Some(expected) {
        return Err(MappingError::UnsupportedNode(id.to_owned()));
    }
    let fields = value.get("inputs").and_then(Value::as_object).ok_or_else(|| bad(id, "inputs"))?;
    for &name in names {
        if !fields.contains_key(name) {
            return Err(bad(id, name));
        }
    }
    if names.len() != fields.len() {
        return Err(MappingError::UnsupportedNode(id.to_owned()));
    }
    Ok(fields)
}

fn bad(id: &str, name: &'static str) -> MappingError {
    MappingError::BadInput(id.to_owned(), name)
}

fn link(id: &str, fields: &Object, key: &'static str, port: u64) -> Result<String> {
    let pair = fields[key].as_array().ok_or_else(|| bad(id, key))?;
    if pair.len() != 2 || pair[1].as_u64() != Some(port) {
        return Err(bad(id, key));
    }
    pair[0].as_str().filter(|v| valid_id(v)).map(str::to_owned).ok_or_else(|| bad(id, key))
}

fn string(id: &str, fields: &Object, key: &'static str) -> Result<()> {
    let s = fields[key].as_str().ok_or_else(|| bad(id, key))?;
    if s.contains('\0') || s.len() > MAX_TEXT || (key != "text" && (s.trim().is_empty() || s.len() > 1024)) {
        return Err(bad(id, key));
    }
    Ok(())
}

fn number(id: &str, fields: &Object, key: &'static str, min: f64, max: f64) -> Result<()> {
    if !fields[key].as_f64().is_some_and(|n| (min..=max).contains(&n)) {
        return Err(bad(id, key));
    }
    Ok(())
}

/// Editable projection supports one image per request, never an implicit batch.
fn validate_sampler<'a>(nodes: &'a Object, id: &str) -> Result<&'a Object> {
    let fields = inputs(
        nodes,
        id,
        "KSampler",
        &[
            "cfg",
            "denoise",
            "latent_image",
            "model",
            "positive",
            "negative",
            "sampler_name",
            "scheduler",
            "seed",
            "steps",
        ],
    )?;
    fields["seed"].as_u64().ok_or_else(|| bad(id, "seed"))?;
    if !matches!(fields["steps"].as_u64(), Some(1..=10_000)) {
        return Err(bad(id, "steps"));
    }
    number(id, fields, "cfg", 0., 100.)?;
    number(id, fields, "denoise", 0., 1.)?;
    string(id, fields, "sampler_name")?;
    string(id, fields, "scheduler")?;
    Ok(fields)
}

fn validate_latent(nodes: &Object, id: &str) -> Result<()> {
    let latent = inputs(nodes, id, "EmptyLatentImage", &["width", "height", "batch_size"])?;
    if latent["batch_size"].as_u64() != Some(1) {
        return Err(bad(id, "batch_size"));
    }
    for dim in ["width", "height"] {
        if !latent[dim].as_u64().is_some_and(|v| (16..=16_384).contains(&v) && v % 8 == 0) {
            return Err(bad(id, dim));
        }
    }
    Ok(())
}

impl Mapping {
    /// Walk backwards from the chosen output, not node titles, ids or map order.
    pub fn bind(workflow: &Value, selected_output: Option<&str>) -> Result<Self> {
        let nodes = graph(workflow)?;
        let output = if let Some(id) = selected_output {
            node(nodes, id)?;
            id.to_owned()
        } else {
            let mut ids: Vec<_> = nodes
                .iter()
                .filter(|(_, v)| matches!(class(v), Some("SaveImage" | "PreviewImage")))
                .map(|(id, _)| id.clone())
                .collect();
            ids.sort();
            match ids.len() {
                0 => return Err(MappingError::MissingOutput),
                1 => ids.remove(0),
                _ => return Err(MappingError::ChooseOutput(ids)),
            }
        };
        let preview = class(node(nodes, &output)?) == Some("PreviewImage");
        let out = if preview {
            inputs(nodes, &output, "PreviewImage", &["images"])?
        } else {
            let out = inputs(nodes, &output, "SaveImage", &["images", "filename_prefix"])?;
            string(&output, out, "filename_prefix")?;
            out
        };
        let decode = link(&output, out, "images", 0)?;
        let decoder = inputs(nodes, &decode, "VAEDecode", &["samples", "vae"])?;
        let sampler = link(&decode, decoder, "samples", 0)?;
        let fields = validate_sampler(nodes, &sampler)?;
        let latent = link(&sampler, fields, "latent_image", 0)?;
        validate_latent(nodes, &latent)?;

        let mut model = link(&sampler, fields, "model", 0)?;
        let positive = link(&sampler, fields, "positive", 0)?;
        let negative = link(&sampler, fields, "negative", 0)?;
        if positive == negative {
            return Err(MappingError::SharedPrompt);
        }
        for id in [&positive, &negative] {
            let text = inputs(nodes, id, "CLIPTextEncode", &["clip", "text"])?;
            string(id, text, "text")?;
            if link(id, text, "clip", 1)? != model {
                return Err(bad(id, "clip"));
            }
        }

        let mut loras = Vec::new();
        let mut seen = BTreeSet::new();
        while class(node(nodes, &model)?) == Some("LoraLoader") {
            if !seen.insert(model.clone()) {
                return Err(MappingError::Cycle);
            }
            if loras.len() == MAX_LORAS {
                return Err(MappingError::Limit);
            }
            let loader = inputs(
                nodes,
                &model,
                "LoraLoader",
                &["model", "clip", "lora_name", "strength_model", "strength_clip"],
            )?;
            string(&model, loader, "lora_name")?;
            for strength in ["strength_model", "strength_clip"] {
                number(&model, loader, strength, -100., 100.)?;
            }
            let parent = link(&model, loader, "model", 0)?;
            if link(&model, loader, "clip", 1)? != parent {
                return Err(bad(&model, "clip"));
            }
            loras.push(model);
            model = parent;
        }
        let loader = inputs(nodes, &model, "CheckpointLoaderSimple", &["ckpt_name"])?;
        string(&model, loader, "ckpt_name")?;
        if link(&decode, decoder, "vae", 2)? != model {
            return Err(bad(&decode, "vae"));
        }
        Ok(Self { output, preview, decode, sampler, positive, negative, latent, checkpoint: model, loras })
    }

    /// Host-owned mapping record. No prompts, filesystem names, model details or credentials.
    pub fn record(&self) -> Value {
        json!({
            "version": 1, "output": self.output, "preview": self.preview,
            "decoder": self.decode, "sampler": self.sampler, "positive": self.positive,
            "negative": self.negative, "latent": self.latent, "checkpoint": self.checkpoint,
            "loras": self.loras,
        })
    }

    pub fn restore(workflow: &Value, record: &Value) -> Result<Self> {
        let id = record.get("output").and_then(Value::as_str).ok_or(MappingError::StaleMapping)?;
        let current = Self::bind(workflow, Some(id))?;
        if current.record() != *record {
            return Err(MappingError::StaleMapping);
        }
        Ok(current)
    }

    /// Revalidate against the current graph and return a detached preview of only
    /// the selected branch. Never execute or treat a mapping as user consent.
    pub fn preview(&self, workflow: &Value, edits: Edits<'_>) -> Result<Value> {
        if Self::bind(workflow, Some(&self.output))? != *self {
            return Err(MappingError::StaleMapping);
        }
        let mut projected = Object::new();
        for id in [
            &self.output,
            &self.decode,
            &self.sampler,
            &self.positive,
            &self.negative,
            &self.latent,
            &self.checkpoint,
        ]
        .into_iter()
        .chain(&self.loras)
        {
            let source = &workflow[id];
            projected
                .insert(id.clone(), json!({"class_type":source["class_type"], "inputs":source["inputs"]}));
        }
        let mut graph = Value::Object(projected);
        for value in [edits.positive, edits.negative, edits.sampler_name, edits.scheduler] {
            if value.is_some_and(|s| s.len() > MAX_TEXT) {
                return Err(MappingError::Limit);
            }
        }
        if let Some(value) = edits.positive {
            graph[&self.positive]["inputs"]["text"] = json!(value);
        }
        if let Some(value) = edits.negative {
            graph[&self.negative]["inputs"]["text"] = json!(value);
        }
        let sample = &mut graph[&self.sampler]["inputs"];
        if let Some(value) = edits.seed {
            sample["seed"] = json!(value);
        }
        if let Some(value) = edits.steps {
            sample["steps"] = json!(value);
        }
        if let Some(value) = edits.cfg {
            sample["cfg"] = json!(value);
        }
        if let Some(value) = edits.sampler_name {
            sample["sampler_name"] = json!(value);
        }
        if let Some(value) = edits.scheduler {
            sample["scheduler"] = json!(value);
        }
        if let Some((width, height)) = edits.size {
            graph[&self.latent]["inputs"]["width"] = json!(width);
            graph[&self.latent]["inputs"]["height"] = json!(height);
        }
        Self::bind(&graph, Some(&self.output))?;
        Ok(graph)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_require_a_numeric_string_id_and_exact_integer_port() {
        for value in [
            json!([3, 0]),
            json!(["3", -1]),
            json!(["3", 0.0]),
            json!(["3", 0, 1]),
            json!(["30:1", 0]),
            json!(["", 0]),
            json!(["123456789012345678901", 0]),
            json!("3"),
        ] {
            let fields = Object::from_iter([("pin".into(), value)]);
            assert_eq!(link("1", &fields, "pin", 0), Err(bad("1", "pin")));
        }
    }

    #[test]
    fn validate_dimensions_without_converting_decimals_or_batch_sizes() {
        let mut graph = json!({"1":{"class_type":"EmptyLatentImage","inputs":{
            "width":16,"height":16384,"batch_size":1
        }}});
        assert!(validate_latent(graph.as_object().unwrap(), "1").is_ok());
        for value in [json!(16.0), json!(8), json!(16392), json!("1024"), json!(-16)] {
            graph["1"]["inputs"]["width"] = value;
            assert_eq!(validate_latent(graph.as_object().unwrap(), "1"), Err(bad("1", "width")));
        }
    }
}
