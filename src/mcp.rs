//! Minimal Model Context Protocol (MCP) server over stdio.
//!
//! Speaks newline-delimited JSON-RPC 2.0: `initialize`, `ping`,
//! `tools/list`, and `tools/call` for the `ime_*` metadata tools. The tools
//! wrap the same read/write pipeline as the CLI; stdin is the protocol
//! channel, so image-from-stdin modes are unavailable while serving.

use std::io::{BufRead, Write};
use std::path::Path;

use serde_json::{Value, json};

use crate::error::Error;
use crate::{info_path, read_metadata_path, set_metadata_path, wipe_metadata_path};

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
            let value = read_metadata_path(Path::new(&required_path(&args)?)).map_err(|err| err.to_string())?;
            Ok(tool_ok(&value))
        }
        "ime_info" => {
            let value = info_path(Path::new(&required_path(&args)?)).map_err(|err| err.to_string())?;
            Ok(tool_ok(&value))
        }
        "ime_set_metadata" => {
            let path = required_path(&args)?;
            let payload = args.get("payload").ok_or_else(|| "missing required argument 'payload'".to_string())?;
            let value = set_metadata_path(Path::new(&path), payload, bool_arg(&args, "dry_run")?, bool_arg(&args, "backup")?).map_err(|err| err.to_string())?;
            Ok(tool_ok(&value))
        }
        "ime_wipe_metadata" => {
            let path = required_path(&args)?;
            let value = wipe_metadata_path(Path::new(&path), bool_arg(&args, "dry_run")?, bool_arg(&args, "backup")?).map_err(|err| err.to_string())?;
            Ok(tool_ok(&value))
        }
        _ => Err(format!("unknown tool '{name}'")),
    }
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
