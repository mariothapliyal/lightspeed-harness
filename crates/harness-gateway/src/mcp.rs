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
    let mut line = Vec::new();
    loop {
        line.clear();
        if (&mut input)
            .take(MAX_REQUEST_BYTES + 1)
            .read_until(b'\n', &mut line)?
            == 0
        {
            return Ok(());
        }
        if line.len() as u64 > MAX_REQUEST_BYTES {
            write_message(
                &mut output,
                &error(&Value::Null, -32700, "Message is too large"),
            )?;
            return Ok(());
        }
        let response = match serde_json::from_slice(&line) {
            Ok(value) => handle(hub, identity, &value)?,
            Err(_) => Some(error(&Value::Null, -32700, "Parse error")),
        };
        if let Some(response) = response {
            write_message(&mut output, &response)?;
        }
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
    let valid_id = |id: &Value| id.is_string() || id.is_i64() || id.is_u64() || id.is_null();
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
            match call(
                hub,
                identity,
                name,
                params.get("arguments").unwrap_or(&empty),
            ) {
                Ok(result) => json!({
                    "content": [{"type": "text", "text": serde_json::to_string(&result)?}],
                    "isError": !result.ok,
                }),
                Err(CallError::UnknownTool) => return Ok(Some(error(id, -32602, "Unknown tool"))),
                Err(CallError::InvalidArguments(message)) => {
                    return Ok(Some(error(id, -32602, &message)))
                }
                Err(CallError::Internal(message)) => return Ok(Some(error(id, -32603, &message))),
            }
        }
        _ => return Ok(Some(error(id, -32601, "Method not found"))),
    };
    Ok(Some(json!({"jsonrpc": "2.0", "id": id, "result": result})))
}
