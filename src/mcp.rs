//! Minimal Model Context Protocol (MCP) server over stdio.
//!
//! Speaks newline-delimited JSON-RPC 2.0: `initialize`, `ping`,
//! `tools/list`, and `tools/call` for the `ime_*` metadata tools. The tools
//! wrap the same read/write pipeline as the CLI; stdin is the protocol
//! channel, so image-from-stdin modes are unavailable while serving.

use std::io::{BufRead, Write};

use serde_json::{Value, json};

use crate::error::Error;
use crate::{format, info_value, merge, meta, write};

const PROTOCOL_VERSION: &str = "2024-11-05";

/// Serve MCP requests until the client closes stdin.
pub fn serve_mcp() -> Result<(), Error> {
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let line = line.map_err(|err| Error::runtime(format!("cannot read MCP input: {err}")))?;
        if line.trim().is_empty() {
            continue;
        }
        if let Some(response) = handle_line(&line) {
            let mut text = serde_json::to_string(&response).map_err(|err| Error::runtime(format!("cannot encode MCP response: {err}")))?;
            text.push('\n');
            stdout.write_all(text.as_bytes()).map_err(|err| Error::runtime(format!("cannot write MCP response: {err}")))?;
            stdout.flush().map_err(|err| Error::runtime(format!("cannot write MCP response: {err}")))?;
        }
    }
    Ok(())
}

fn handle_line(line: &str) -> Option<Value> {
    let request: Value = match serde_json::from_str(line) {
        Ok(request) => request,
        Err(_) => return Some(error_response(Value::Null, -32700, "Parse error")),
    };
    let id = request.get("id").cloned().unwrap_or(Value::Null);
    let is_notification = request.get("id").is_none();
    let method = request.get("method").and_then(Value::as_str).unwrap_or("");
    let params = request.get("params").cloned().unwrap_or(Value::Null);
    match method {
        "initialize" => {
            let protocol_version = params.get("protocolVersion").and_then(Value::as_str).unwrap_or(PROTOCOL_VERSION);
            Some(success_response(
                id,
                json!({
                    "protocolVersion": protocol_version,
                    "capabilities": { "tools": {} },
                    "serverInfo": { "name": "ime", "version": env!("CARGO_PKG_VERSION") },
                }),
            ))
        }
        "ping" => Some(success_response(id, json!({}))),
        "tools/list" => Some(success_response(id, json!({ "tools": tools() }))),
        "tools/call" => Some(match call_tool(&params) {
            Ok(result) => success_response(id, result),
            Err(message) => success_response(id, tool_error(&message)),
        }),
        _ if is_notification => None,
        _ => Some(error_response(id, -32601, "Method not found")),
    }
}

fn success_response(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn error_response(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

fn tool_ok(value: &Value) -> Value {
    let text = serde_json::to_string(value).unwrap_or_default();
    json!({ "content": [{ "type": "text", "text": text }], "isError": false })
}

fn tool_error(message: &str) -> Value {
    json!({ "content": [{ "type": "text", "text": message }], "isError": true })
}

fn tools() -> Value {
    let path_property = json!({ "type": "string", "description": "Path to a PNG, JPEG, WebP or TIFF image file." });
    let dry_run_property = json!({ "type": "boolean", "description": "Compute the result without writing anything; returns the would-be metadata.", "default": false });
    let backup_property = json!({ "type": "boolean", "description": "Copy the file to <file>.bak before rewriting it.", "default": false });
    json!([
        {
            "name": "ime_read_metadata",
            "description": "Read all metadata (standard EXIF tags plus the custom section) of an image file as JSON.",
            "inputSchema": {
                "type": "object",
                "properties": { "path": path_property },
                "required": ["path"],
                "additionalProperties": false,
            },
        },
        {
            "name": "ime_info",
            "description": "Print file facts (format, size, dimensions, animation flag, tag counts) without dumping the tags.",
            "inputSchema": {
                "type": "object",
                "properties": { "path": path_property },
                "required": ["path"],
                "additionalProperties": false,
            },
        },
        {
            "name": "ime_set_metadata",
            "description": "Merge a JSON payload into an image's metadata in place. The payload has optional \"exif\" and \"custom\" sections (same shape as the --set JSON); null, \"\", {} and [] values delete keys.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": path_property,
                    "payload": { "type": "object", "description": "Metadata payload with optional \"exif\" and/or \"custom\" object sections." },
                    "dry_run": dry_run_property,
                    "backup": backup_property,
                },
                "required": ["path", "payload"],
                "additionalProperties": false,
            },
        },
        {
            "name": "ime_wipe_metadata",
            "description": "Remove all metadata (EXIF, custom keys, ICC profile, ancillary chunks) from an image file in place.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": path_property,
                    "dry_run": dry_run_property,
                    "backup": backup_property,
                },
                "required": ["path"],
                "additionalProperties": false,
            },
        },
    ])
}

fn call_tool(params: &Value) -> Result<Value, String> {
    let name = params.get("name").and_then(Value::as_str).ok_or_else(|| "missing tool name".to_string())?;
    let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
    match name {
        "ime_read_metadata" => {
            let path = required_path(&args)?;
            let bytes = read_file(&path)?;
            let detected = detect(&bytes, &path)?;
            let value = meta::read_metadata(&bytes, detected).map_err(|err| err.to_string())?.to_value();
            Ok(tool_ok(&value))
        }
        "ime_info" => {
            let path = required_path(&args)?;
            let bytes = read_file(&path)?;
            let value = info_value(&path, &bytes).map_err(|err| err.to_string())?;
            Ok(tool_ok(&value))
        }
        "ime_set_metadata" => {
            let path = required_path(&args)?;
            let payload = args.get("payload").ok_or_else(|| "missing required argument 'payload'".to_string())?;
            let payload_text = serde_json::to_string(payload).map_err(|err| err.to_string())?;
            let parsed = merge::parse_set_payload(&payload_text).map_err(|err| err.to_string())?;
            let outcome = apply_write(&path, &parsed, bool_arg(&args, "dry_run")?, bool_arg(&args, "backup")?)?;
            Ok(tool_ok(&outcome))
        }
        "ime_wipe_metadata" => {
            let path = required_path(&args)?;
            let bytes = read_file(&path)?;
            let detected = detect(&bytes, &path)?;
            let outcome = write::apply_wipe(&bytes, detected).map_err(|err| err.to_string())?;
            let result = finish(&path, &bytes, detected, outcome, bool_arg(&args, "dry_run")?, bool_arg(&args, "backup")?)?;
            Ok(tool_ok(&result))
        }
        _ => Err(format!("unknown tool '{name}'")),
    }
}

fn apply_write(path: &str, payload: &merge::SetPayload, dry_run: bool, backup: bool) -> Result<Value, String> {
    let bytes = read_file(path)?;
    let detected = detect(&bytes, path)?;
    let outcome = write::apply_set(&bytes, detected, std::slice::from_ref(payload)).map_err(|err| err.to_string())?;
    finish(path, &bytes, detected, outcome, dry_run, backup)
}

/// Verify a write result and either report it (dry run) or store it in place.
fn finish(path: &str, source: &[u8], detected: format::ImageFormat, outcome: write::WriteOutcome, dry_run: bool, backup: bool) -> Result<Value, String> {
    write::verify(source, &outcome.bytes, detected).map_err(|err| err.to_string())?;
    if dry_run {
        let value = meta::read_metadata(&outcome.bytes, detected).map_err(|err| err.to_string())?.to_value();
        return Ok(value);
    }
    if outcome.changed {
        if backup {
            crate::backup_file(std::path::Path::new(path)).map_err(|err| err.to_string())?;
        }
        write::write_atomic(std::path::Path::new(path), &outcome.bytes).map_err(|err| err.to_string())?;
    }
    Ok(json!({ "changed": outcome.changed, "dropped_unknown_tags": outcome.unknown_tags }))
}

fn required_path(args: &Value) -> Result<String, String> {
    args.get("path").and_then(Value::as_str).map(str::to_string).ok_or_else(|| "missing required argument 'path'".to_string())
}

fn bool_arg(args: &Value, name: &str) -> Result<bool, String> {
    match args.get(name) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(value)) => Ok(*value),
        Some(_) => Err(format!("argument '{name}' must be a boolean")),
    }
}

fn read_file(path: &str) -> Result<Vec<u8>, String> {
    std::fs::read(path).map_err(|err| format!("cannot read file '{path}': {err}"))
}

fn detect(bytes: &[u8], path: &str) -> Result<format::ImageFormat, String> {
    format::detect(bytes).ok_or_else(|| format!("unsupported image format in '{path}': expected PNG, JPEG, WebP, or TIFF (detected by magic bytes)"))
}
