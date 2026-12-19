use std::io::Write as _;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use serde_json::{Value, json};

fn fixture(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
}

/// Drive one `ime --mcp` session: send every request line, close stdin, and
/// collect the JSON-RPC responses in order.
fn run_mcp(requests: &[Value]) -> Vec<Value> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_ime")).arg("--mcp").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().expect("spawn ime --mcp");
    let mut stdin = child.stdin.take().unwrap();
    for request in requests {
        writeln!(stdin, "{request}").unwrap();
    }
    drop(stdin);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "server must exit cleanly on EOF: {}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8_lossy(&output.stdout).lines().filter(|line| !line.trim().is_empty()).map(|line| serde_json::from_str(line).expect("every response line must be JSON")).collect()
}

fn by_id(responses: &[Value], id: i64) -> &Value {
    responses.iter().find(|response| response["id"] == id).unwrap_or_else(|| panic!("no response for id {id}: {responses:?}"))
}

fn tool_text(result: &Value) -> Value {
    let text = result["content"][0]["text"].as_str().expect("tool result must carry text content");
    serde_json::from_str(text).expect("tool text must be JSON")
}

#[test]
fn mcp_initialize_list_and_call_tools() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("photo.png");
    std::fs::copy(fixture("photo.png"), &target).unwrap();
    let target = target.to_string_lossy().into_owned();
    let fixture_path = fixture("photo.png").to_string_lossy().into_owned();

    let responses = run_mcp(&[
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": {"name": "test", "version": "0"}}}),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized", "params": {}}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}}),
        json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "ime_read_metadata", "arguments": {"path": fixture_path}}}),
        json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "ime_set_metadata", "arguments": {"path": target, "payload": {"exif": {"Make": "McpMake"}}}}}),
        json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {"name": "ime_read_metadata", "arguments": {"path": target}}}),
        json!({"jsonrpc": "2.0", "id": 6, "method": "tools/call", "params": {"name": "ime_wipe_metadata", "arguments": {"path": target}}}),
        json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": {"name": "ime_nope", "arguments": {}}}),
        json!({"jsonrpc": "2.0", "id": 8, "method": "resources/list", "params": {}}),
    ]);

    let init = &by_id(&responses, 1)["result"];
    assert_eq!(init["serverInfo"]["name"], "ime");
    assert_eq!(init["protocolVersion"], "2024-11-05");

    let tool_names: Vec<&str> = by_id(&responses, 2)["result"]["tools"].as_array().unwrap().iter().map(|tool| tool["name"].as_str().unwrap()).collect();
    assert_eq!(tool_names, ["ime_read_metadata", "ime_info", "ime_set_metadata", "ime_wipe_metadata"]);

    let read = by_id(&responses, 3)["result"].clone();
    assert_eq!(read["isError"], false);
    assert_eq!(tool_text(&read)["exif"]["Make"], "TestMake");

    assert_eq!(by_id(&responses, 4)["result"]["isError"], false, "set must succeed");
    let reread = by_id(&responses, 5)["result"].clone();
    assert_eq!(tool_text(&reread)["exif"]["Make"], "McpMake", "set through MCP must persist");
    assert_eq!(by_id(&responses, 6)["result"]["isError"], false, "wipe must succeed");
    assert_eq!(by_id(&responses, 7)["result"]["isError"], true, "unknown tool must be a tool-level error");
    assert_eq!(by_id(&responses, 8)["error"]["code"], -32601, "unknown method must be a JSON-RPC error");
}

#[test]
fn mcp_rejects_other_arguments() {
    let status = Command::new(env!("CARGO_BIN_EXE_ime")).arg("--mcp").arg("--wipe").stdin(Stdio::null()).status().unwrap();
    assert_eq!(status.code(), Some(2));
}
