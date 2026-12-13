//! MCP's newline-delimited JSON-RPC stdio transport.

use std::io::{self, BufRead, Read, Write};

use harness_core::Hub;
use serde_json::{json, Map, Value};

use crate::{call, tools_for, CallError, Identity, MAX_REQUEST_BYTES};

const PROTOCOL_VERSION: &str = "2025-06-18";

pub fn serve(
    hub: &Hub,
    identity: &Identity,
    mut input: impl BufRead,
    mut output: impl Write,
) -> io::Result<()> {
    serve_with_limit(hub, identity, &mut input, &mut output, MAX_REQUEST_BYTES)
}

fn serve_with_limit(
    hub: &Hub,
    identity: &Identity,
    input: &mut impl BufRead,
    output: &mut impl Write,
    max_bytes: u64,
) -> io::Result<()> {
    let mut line = Vec::new();
    loop {
        line.clear();
        if input.take(max_bytes + 1).read_until(b'\n', &mut line)? == 0 {
            return Ok(());
        }
        if line.len() as u64 > max_bytes {
            // Drain the remainder of the oversized line so the session stays aligned.
            if !line.ends_with(b"\n") {
                drain_to_newline(input)?;
            }
            write_message(output, &error(&Value::Null, -32700, "Message is too large"))?;
            continue;
        }
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let response = match serde_json::from_slice(&line) {
            Ok(value) => handle(hub, identity, &value)?,
            Err(_) => Some(error(&Value::Null, -32700, "Parse error")),
        };
        if let Some(response) = response {
            write_message(output, &response)?;
        }
    }
}

fn drain_to_newline(input: &mut impl BufRead) -> io::Result<()> {
    loop {
        let buf = input.fill_buf()?;
        if buf.is_empty() {
            return Ok(());
        }
        if let Some(pos) = buf.iter().position(|&b| b == b'\n') {
            input.consume(pos + 1);
            return Ok(());
        }
        let len = buf.len();
        input.consume(len);
    }
}

fn write_message(output: &mut impl Write, value: &Value) -> io::Result<()> {
    serde_json::to_writer(&mut *output, value)?;
    output.write_all(b"\n")?;
    output.flush()
}

fn error(id: &Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

fn handle(hub: &Hub, identity: &Identity, request: &Value) -> io::Result<Option<Value>> {
    // MCP 2025-06-18 forbids `null` as a request ID; only strings and integers are valid.
    let valid_id = |id: &Value| id.is_string() || id.is_i64() || id.is_u64();
    let id = request.get("id").filter(|id| valid_id(id));
    let Some(method) = request["method"]
        .as_str()
        .filter(|_| request["jsonrpc"] == "2.0" && (request.get("id").is_none() || id.is_some()))
    else {
        return Ok(Some(error(
            id.unwrap_or(&Value::Null),
            -32600,
            "Invalid Request",
        )));
    };
    let Some(id) = id else {
        // The initialized notification (like any notification) has no response.
        return Ok(None);
    };
    let empty = Map::new();
    let params = match request.get("params") {
        Some(Value::Object(params)) => params,
        Some(_) => return Ok(Some(error(id, -32602, "Params must be an object"))),
        None => &empty,
    };
    let result = match method {
        "initialize" => {
            if !params.get("protocolVersion").is_some_and(Value::is_string) {
                return Ok(Some(error(
                    id,
                    -32602,
                    "Initialize needs a protocolVersion",
                )));
            }
            if !params.get("capabilities").is_some_and(Value::is_object)
                || !params
                    .get("clientInfo")
                    .is_some_and(|info| info["name"].is_string() && info["version"].is_string())
            {
                return Ok(Some(error(
                    id,
                    -32602,
                    "Initialize needs capabilities and clientInfo with a name and version",
                )));
            }
            json!({"protocolVersion": PROTOCOL_VERSION, "capabilities": {"tools": {}},
                "serverInfo": {"name": "lightspeed-harness", "version": env!("CARGO_PKG_VERSION")}})
        }
        "ping" => json!({}),
        "tools/list" => json!({"tools": tools_for(identity.role())}),
        "tools/call" => {
            let Some(name) = params.get("name").and_then(Value::as_str) else {
                return Ok(Some(error(id, -32602, "Tool name must be a string")));
            };
            let empty = json!({});
            let arguments = match params.get("arguments") {
                None | Some(Value::Null) => &empty,
                Some(value) => value,
            };
            let tool_result = match call(hub, identity, name, arguments) {
                Ok(result) => result,
                Err(CallError::Internal(result)) => *result,
                Err(CallError::UnknownTool) => return Ok(Some(error(id, -32602, "Unknown tool"))),
                Err(CallError::InvalidArguments(message)) => {
                    return Ok(Some(error(id, -32602, &message)))
                }
                Err(CallError::Fault(message)) => return Ok(Some(error(id, -32603, &message))),
            };
            json!({
                "content": [{"type": "text", "text": serde_json::to_string(&tool_result)?}],
                "isError": !tool_result.ok,
            })
        }
        _ => return Ok(Some(error(id, -32601, "Method not found"))),
    };
    Ok(Some(json!({"jsonrpc": "2.0", "id": id, "result": result})))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::io::Cursor;

    use harness_core::{ActorId, TenantId};

    use super::*;

    fn run_mcp(input: &str, max_bytes: u64) -> Vec<Value> {
        let dir = tempfile::tempdir().unwrap();
        let hub = Hub::open(dir.path());
        let identity = Identity::new(
            TenantId::parse("buyer").unwrap(),
            ActorId::parse("agent").unwrap(),
        );
        let mut cursor = Cursor::new(input.as_bytes());
        let mut out = Vec::new();
        serve_with_limit(&hub, &identity, &mut cursor, &mut out, max_bytes).unwrap();
        String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    #[test]
    fn mcp_rejects_null_id_skips_blanks_coerces_null_arguments_and_survives_oversized_lines() {
        let messages = concat!(
            "\n   \n",
            "{\"jsonrpc\":\"2.0\",\"id\":null,\"method\":\"ping\"}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":{\"name\":\"part.list\",\"arguments\":null}}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"ping\",\"padding\":\"XXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXXX\"}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"ping\"}\n"
        );
        let responses = run_mcp(messages, 128);
        assert_eq!(responses.len(), 4, "{responses:?}");
        // Null ID rejected with -32600.
        assert_eq!(responses[0]["error"]["code"], -32600);
        // Null arguments coerced to {} and succeeds.
        assert_eq!(responses[1]["id"], 1);
        assert_eq!(responses[1]["result"]["isError"], false);
        // Oversized line returns -32700 without exiting; subsequent ping succeeds.
        assert_eq!(responses[2]["error"]["code"], -32700);
        assert_eq!(responses[3]["id"], 3);
        assert_eq!(responses[3]["result"], json!({}));
    }
}
