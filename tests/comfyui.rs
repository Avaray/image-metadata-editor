mod common;

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use common::{fixture, read_json, run_ime, work_copy};

fn write_workflow(dir: &Path, value: &Value) -> PathBuf {
    let path = dir.join("workflow.json");
    std::fs::write(&path, serde_json::to_string(value).unwrap()).unwrap();
    path
}

fn sample_workflow() -> Value {
    json!({"last_node_id": 7, "nodes": [{"id": 1, "type": "KSampler"}], "links": []})
}

#[test]
fn embed_and_extract_comfyui_workflow_on_png() {
    let (dir, path) = work_copy("photo.png");
    let workflow = sample_workflow();
    let workflow_path = write_workflow(dir.path(), &workflow);

    run_ime().arg(&path).arg("--embed-comfyui-workflow").arg(&workflow_path).assert().success();
    assert_eq!(read_json(&path)["custom"]["PngText"]["workflow"], workflow, "workflow must land in the PNG workflow chunk");

    let extracted_path = dir.path().join("extracted.json");
    run_ime().arg(&path).arg("--extract-comfyui-workflow").arg(&extracted_path).assert().success();
    let extracted: Value = serde_json::from_slice(&std::fs::read(&extracted_path).unwrap()).unwrap();
    assert_eq!(extracted, workflow);
}

#[test]
fn embed_comfyui_workflow_on_jpeg_lands_in_user_comment() {
    let (dir, path) = work_copy("photo.jpg");
    let workflow = sample_workflow();
    let workflow_path = write_workflow(dir.path(), &workflow);

    run_ime().arg(&path).arg("--embed-comfyui-workflow").arg(&workflow_path).assert().success();
    assert_eq!(read_json(&path)["custom"]["UserComment"]["workflow"], workflow);
}

#[test]
fn extract_without_workflow_is_a_runtime_error() {
    let (dir, path) = work_copy("bare.png");
    let out = dir.path().join("extracted.json");
    run_ime().arg(&path).arg("--extract-comfyui-workflow").arg(&out).assert().failure().code(1);
    assert!(!out.exists(), "no workflow file may be written on failure");
}

#[test]
fn comfyui_flags_reject_bad_combinations() {
    let file = fixture("photo.png");
    run_ime().arg(&file).arg("--extract-comfyui-workflow").arg("x.json").arg("--wipe").assert().failure().code(2);
    run_ime().arg(&file).arg("--extract-comfyui-workflow").arg("x.json").arg("--embed-comfyui-workflow").arg("y.json").assert().failure().code(2);
    run_ime().arg(&file).arg("--embed-comfyui-workflow").arg("y.json").arg("--set").arg("{}").assert().failure().code(2);
}
