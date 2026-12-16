//! Synthetic API-format workflows; no server, model files, or generation.
use huige_provider::comfy_workflow::{Edits, Mapping, MappingError::*};
use serde_json::{Value, json};

fn workflow() -> Value {
    json!({
        "84":{"class_type":"PreviewImage", "inputs":{"images":["35",0]}},
        "35":{"class_type":"VAEDecode", "inputs":{"samples":["20",0],"vae":["2",2]}},
        "20":{"class_type":"KSampler", "inputs":{
            "model":["2",0],"positive":["91",0],"negative":["17",0],"latent_image":["4",0],
            "seed":0, "steps":25,"cfg":6.5,"sampler_name":"euler","scheduler":"normal","denoise":1.0
        }},
        "91":{"class_type":"CLIPTextEncode","inputs":{"clip":["2",1],"text":"海边"},"_meta":{"title":"negative"}},
        "17":{"class_type":"CLIPTextEncode","inputs":{"clip":["2",1],"text":"雾"}},
        "4":{"class_type":"EmptyLatentImage","inputs":{"width":832,"height":1216,"batch_size":1}},
        "2":{"class_type":"CheckpointLoaderSimple","inputs":{"ckpt_name":"fixture.safetensors"}}
    })
}

fn with_lora(mut graph: Value) -> Value {
    graph["20"]["inputs"]["model"] = json!(["10", 0]);
    for id in ["91", "17"] {
        graph[id]["inputs"]["clip"] = json!(["10", 1]);
    }
    for (id, parent) in [("10", "9"), ("9", "2")] {
        graph[id] = json!({"class_type":"LoraLoader","inputs":{
            "model":[parent,0],"clip":[parent,1],"lora_name":"local-fixture","strength_model":0.9,"strength_clip":0.4,
        }});
    }
    graph
}

#[test]
fn follows_links_and_previews_current_values_without_mutating_original() {
    let mut workflow = with_lora(workflow());
    let mapping = Mapping::bind(&workflow, None).unwrap();
    let record = mapping.record();
    assert_eq!(record["loras"], json!(["10", "9"]));
    assert_eq!(record["positive"], "91");
    assert_eq!(record["negative"], "17");
    let wire = record.to_string();
    for private in ["海边", "雾", "fixture", "safetensors", "strength_model"] {
        assert!(!wire.contains(private));
    }
    workflow["17"]["inputs"]["text"] = json!("手动新词");
    let saved = serde_json::from_str(&wire).unwrap();
    let loaded = Mapping::restore(&workflow, &saved).unwrap();
    assert_eq!(loaded, mapping);
    let original = workflow.clone();
    let preview = loaded
        .preview(
            &workflow,
            Edits {
                positive: Some("浪花"),
                seed: Some(u64::MAX),
                steps: Some(30),
                cfg: Some(7.5),
                size: Some((1216, 832)),
                sampler_name: Some("heun"),
                scheduler: Some("karras"),
                ..Edits::default()
            },
        )
        .unwrap();
    assert_eq!(workflow, original);
    assert_eq!(preview["91"]["inputs"]["text"], "浪花");
    assert_eq!(preview["17"]["inputs"]["text"], "手动新词");
    assert_eq!(preview["20"]["inputs"]["seed"].as_u64(), Some(u64::MAX));
    assert_eq!(preview["20"]["inputs"]["steps"], 30);
    assert_eq!(preview["20"]["inputs"]["cfg"], 7.5);
    assert_eq!(preview["20"]["inputs"]["sampler_name"], "heun");
    assert_eq!(preview["20"]["inputs"]["scheduler"], "karras");
    assert_eq!(preview["4"]["inputs"]["width"], 1216);
    assert_eq!(preview["4"]["inputs"]["height"], 832);
    assert_eq!(preview["10"], workflow["10"]);
    assert!(preview["91"].get("_meta").is_none());
    let cleared = loaded.preview(&workflow, Edits { negative: Some(""), ..Edits::default() }).unwrap();
    assert_eq!(cleared["17"]["inputs"]["text"], "");
}

#[test]
fn ambiguous_outputs_require_selection_and_do_not_copy_other_branches() {
    let mut graph = workflow();
    graph["3"] = json!({"class_type":"SaveImage","inputs":{"images":["35",0],"filename_prefix":"fixture"}});
    graph["12"] = json!({"class_type":"UnrelatedNode","inputs":{"text":"unrelated"}});
    assert_eq!(Mapping::bind(&graph, None), Err(ChooseOutput(vec!["3".into(), "84".into()])));
    let selected = Mapping::bind(&graph, Some("3")).unwrap();
    let projected = selected.preview(&graph, Edits::default()).unwrap();
    assert!(projected.get("84").is_none());
    assert!(projected.get("12").is_none());
    assert_eq!(projected["3"], graph["3"]);
    assert_eq!(Mapping::bind(&graph, Some("91")), Err(UnsupportedNode("91".into())));
    assert_eq!(Mapping::bind(&graph, Some("72")), Err(MissingNode("72".into())));
}

#[test]
fn stale_binding_rejects_rewired_prompts_even_if_all_nodes_still_exist() {
    let mut graph = workflow();
    let old = Mapping::bind(&graph, None).unwrap();
    let mut record = old.record();
    record["version"] = json!(2);
    assert_eq!(Mapping::restore(&graph, &record), Err(StaleMapping));
    graph["20"]["inputs"]["negative"] = json!(["91", 0]);
    assert_eq!(Mapping::bind(&graph, None), Err(SharedPrompt));
    graph["20"]["inputs"]["positive"] = json!(["17", 0]);
    assert!(Mapping::bind(&graph, None).is_ok());
    assert_eq!(Mapping::restore(&graph, &old.record()), Err(StaleMapping));
    assert_eq!(old.preview(&graph, Edits::default()), Err(StaleMapping));
}

#[test]
fn missing_node_or_bad_port_is_actionable_without_echoing_workflow_data() {
    let mut graph = workflow();
    let mapping = Mapping::bind(&graph, None).unwrap();
    graph.as_object_mut().unwrap().remove("17");
    let error = mapping.preview(&graph, Edits::default()).unwrap_err();
    assert_eq!(error, MissingNode("17".into()));
    assert_eq!(error.to_string(), "工作流缺少节点 17");
    graph["20"]["inputs"]["negative"] = json!(["secret-in-a-link", 2]);
    let error = Mapping::bind(&graph, None).unwrap_err();
    assert_eq!(error, BadInput("20".into(), "negative"));
    assert!(!error.to_string().contains("secret"));
    let mut graph = workflow();
    graph["91"]["inputs"]["clip"] = json!(["2", 2]);
    assert_eq!(Mapping::bind(&graph, None), Err(BadInput("91".into(), "clip")));
    graph["91"]["inputs"]["clip"] = json!(["2", 1]);
    graph["20"]["inputs"]["seed"] = json!(["99", 0]);
    assert_eq!(Mapping::bind(&graph, None), Err(BadInput("20".into(), "seed")));
}

#[test]
fn malformed_workflows_and_unverified_custom_nodes_are_not_guessed() {
    for graph in [json!(null), json!({}), json!({"nodes":[]}), json!({"prompt":workflow()})] {
        assert_eq!(Mapping::bind(&graph, None), Err(InvalidGraph));
    }
    let mut graph = workflow();
    graph["35"]["class_type"] = json!("CustomRemoteNode");
    assert_eq!(Mapping::bind(&graph, None), Err(UnsupportedNode("35".into())));
    graph.as_object_mut().unwrap().remove("84");
    assert_eq!(Mapping::bind(&graph, None), Err(MissingOutput));
    let mut graph = workflow();
    graph["20"]["inputs"]["extra"] = json!("do-not-preserve");
    assert_eq!(Mapping::bind(&graph, None), Err(UnsupportedNode("20".into())));
}

#[test]
fn common_lora_chain_rejects_cycles_and_disjoint_model_and_clip() {
    let mut graph = with_lora(workflow());
    graph["9"]["inputs"]["model"] = json!(["10", 0]);
    assert_eq!(Mapping::bind(&graph, None), Err(BadInput("9".into(), "clip")));
    graph["9"]["inputs"]["clip"] = json!(["10", 1]);
    assert_eq!(Mapping::bind(&graph, None), Err(Cycle));
}

#[test]
fn rejects_invalid_or_oversized_edits_without_partial_updates() {
    let graph = workflow();
    let mapping = Mapping::bind(&graph, None).unwrap();
    for edits in [
        Edits { size: Some((15, 512)), ..Default::default() },
        Edits { size: Some((321, 512)), ..Default::default() },
        Edits { steps: Some(0), ..Default::default() },
        Edits { cfg: Some(f64::NAN), ..Default::default() },
        Edits { cfg: Some(101.), ..Default::default() },
        Edits { scheduler: Some(" "), ..Default::default() },
        Edits { positive: Some("a\0b"), ..Default::default() },
        Edits { negative: Some(&"n".repeat(65537)), ..Default::default() },
    ] {
        assert!(mapping.preview(&graph, edits).is_err());
    }
    assert_eq!(graph, workflow());
    let mut graph = graph;
    graph["4"]["inputs"]["batch_size"] = json!(2);
    assert_eq!(Mapping::bind(&graph, None), Err(BadInput("4".into(), "batch_size")));
    for id in 300..557 {
        graph[id.to_string()] = Value::Null;
    }
    assert_eq!(Mapping::bind(&graph, None), Err(Limit));
}
