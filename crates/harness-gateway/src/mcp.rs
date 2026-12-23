//! MCP's newline-delimited JSON-RPC stdio transport.

use std::io::{self, BufRead, Read, Write};
use std::path::Path;
use std::time::Duration;

use harness_core::{Digest, Hub, PartId, Role};
use serde_json::{json, Map, Value};

use crate::discovery::{workflow_steps, AGENT_INSTRUCTIONS};
use crate::registry::tool_list;
use crate::{call, tools_for, CallError, Identity, MAX_REQUEST_BYTES};

pub const PROTOCOL_VERSION: &str = "2025-06-18";
const DESIGN_SKILL: &str = include_str!("../../../.claude/skills/design-autonomous/SKILL.md");
const DESIGN_PROMPT: &str = "design.autonomous";

fn design_instructions() -> &'static str {
    DESIGN_SKILL
        .split_once("\n---\n")
        .map_or(DESIGN_SKILL, |(_, instructions)| instructions.trim())
}

fn design_prompt() -> Value {
    json!({
        "description": "Develop a checked Design proposal autonomously.",
        "messages": [{"role": "user", "content": {"type": "text", "text": design_instructions()}}]
    })
}

pub struct DesignScope {
    pub part: PartId,
    pub revision: Digest,
    pub request: Digest,
}

enum Scope<'a> {
    Request(&'a DesignScope),
    Workspace(&'a Path),
}

#[derive(serde::Deserialize)]
struct OpenDesign {
    part: PartId,
    revision: Digest,
}

impl OpenDesign {
    fn permits(&self, name: &str, args: &Value) -> bool {
        let part = args["part"].as_str() == Some(self.part.as_str());
        let revision = args["revision"].as_str() == Some(self.revision.as_str());
        let base = args["base"].as_str() == Some(self.revision.as_str());
        match name {
            "design.context" => part && revision,
            "design.changes" => part,
            "design.preflight" => base,
            "design.propose" => part && base,
            _ => false,
        }
    }
}

impl Scope<'_> {
    fn open_designs(&self) -> Vec<OpenDesign> {
        match self {
            Self::Request(scope) => vec![OpenDesign {
                part: scope.part.clone(),
                revision: scope.revision.clone(),
            }],
            Self::Workspace(path) => read_open_designs(path).unwrap_or_default(),
        }
    }

    fn permits(&self, designs: &[OpenDesign], name: &str, args: &Value) -> bool {
        if let Self::Request(scope) = self {
            if name == "design.propose"
                && args["request_id"].as_str() != Some(scope.request.as_str())
            {
                return false;
            }
        }
        designs.iter().any(|design| design.permits(name, args))
    }

    fn resolve_arguments(&self, designs: &[OpenDesign], name: &str, args: &Value) -> Option<Value> {
        if !matches!(self, Self::Workspace(_)) {
            return None;
        }
        let args = args.as_object()?;
        let (key, value) = match name {
            "design.context" if !args.contains_key("revision") => {
                let part = args.get("part")?.as_str()?;
                let mut revisions = designs
                    .iter()
                    .filter(|design| design.part.as_str() == part)
                    .map(|design| design.revision.as_str());
                let revision = revisions.next()?;
                if !revisions.all(|other| other == revision) {
                    return None;
                }
                ("revision", revision)
            }
            "design.changes" if !args.contains_key("part") => {
                let part = designs.first()?.part.as_str();
                if !designs.iter().all(|design| design.part.as_str() == part) {
                    return None;
                }
                ("part", part)
            }
            _ => return None,
        };
        let mut resolved = args.clone();
        resolved.insert(key.to_owned(), json!(value));
        Some(Value::Object(resolved))
    }
}

fn read_open_designs(path: &Path) -> Option<Vec<OpenDesign>> {
    let file = std::fs::File::open(path).ok()?;
    let age = file.metadata().ok()?.modified().ok()?.elapsed().ok()?;
    if age > Duration::from_secs(10) {
        return None;
    }
    serde_json::from_reader(file.take(64 * 1024)).ok()
}

const DESIGN_TOOLS: &[&str] = &[
    "design.context",
    "design.preflight",
    "design.propose",
    "design.changes",
];

pub fn serve(
    hub: &Hub,
    identity: &Identity,
    mut input: impl BufRead,
    mut output: impl Write,
) -> io::Result<()> {
    serve_with_limit(
        hub,
        identity,
        &mut input,
        &mut output,
        MAX_REQUEST_BYTES,
        None,
    )
}

pub fn serve_design(
    hub: &Hub,
    identity: &Identity,
    scope: &DesignScope,
    mut input: impl BufRead,
    mut output: impl Write,
) -> io::Result<()> {
    serve_with_limit(
        hub,
        identity,
        &mut input,
        &mut output,
        MAX_REQUEST_BYTES,
        Some(Scope::Request(scope)),
    )
}

pub fn serve_design_workspace(
    hub: &Hub,
    identity: &Identity,
    active_design: &Path,
    mut input: impl BufRead,
    mut output: impl Write,
) -> io::Result<()> {
    serve_with_limit(
        hub,
        identity,
        &mut input,
        &mut output,
        MAX_REQUEST_BYTES,
        Some(Scope::Workspace(active_design)),
    )
}

fn serve_with_limit(
    hub: &Hub,
    identity: &Identity,
    input: &mut impl BufRead,
    output: &mut impl Write,
    max_bytes: u64,
    scope: Option<Scope<'_>>,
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
            Ok(value) => handle_scoped_request(hub, identity, &value, scope.as_ref())?,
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

fn resources_list() -> Value {
    json!({
        "resources": [
            {
                "uri": "lightspeed://capabilities",
                "name": "Shop Capabilities & Lead-Time Schedule",
                "description": "Declared machine travels (mm), supported materials, cutting tool diameters & reaches, lead-time schedule, and live queue load.",
                "mimeType": "application/json"
            },
            {
                "uri": "lightspeed://mandate",
                "name": "Tenant Spending Mandate",
                "description": "Caller tenant's active autonomous ordering spending limit, quantity/material bounds, and expiry.",
                "mimeType": "application/json"
            },
            {
                "uri": "lightspeed://workflow",
                "name": "Lightspeed Agent Workflow",
                "description": "Step-by-step CAD submission, DFM self-healing, NZD quoting, and idempotent ordering workflow.",
                "mimeType": "application/json"
            }
        ]
    })
}

fn read_resource(hub: &Hub, identity: &Identity, uri: &str) -> Result<Value, (i32, String)> {
    match uri {
        "lightspeed://capabilities" => {
            let result = call(hub, identity, "capabilities.get", &json!({}))
                .map_err(|e| (-32603, format!("Failed to read capabilities: {e:?}")))?;
            let text =
                serde_json::to_string_pretty(&result).map_err(|e| (-32603, e.to_string()))?;
            Ok(json!({
                "contents": [{
                    "uri": uri,
                    "mimeType": "application/json",
                    "text": text,
                }]
            }))
        }
        "lightspeed://mandate" => {
            let result = call(hub, identity, "mandate.get", &json!({}))
                .map_err(|e| (-32603, format!("Failed to read spending mandate: {e:?}")))?;
            let text =
                serde_json::to_string_pretty(&result).map_err(|e| (-32603, e.to_string()))?;
            Ok(json!({
                "contents": [{
                    "uri": uri,
                    "mimeType": "application/json",
                    "text": text,
                }]
            }))
        }
        "lightspeed://workflow" => {
            let payload = json!({
                "instructions": AGENT_INSTRUCTIONS,
                "steps": workflow_steps(),
            });
            let text =
                serde_json::to_string_pretty(&payload).map_err(|e| (-32603, e.to_string()))?;
            Ok(json!({
                "contents": [{
                    "uri": uri,
                    "mimeType": "application/json",
                    "text": text,
                }]
            }))
        }
        _ => Err((-32002, format!("Unknown resource URI: {uri}"))),
    }
}

fn prompts_list() -> Value {
    json!({
        "prompts": [
            {"name": DESIGN_PROMPT, "description": "Develop a checked Design proposal autonomously.", "arguments": []},
            {
                "name": "design_quote_and_order",
                "description": "Take a mechanical part requirement from CAD upload through DFM verification, self-healing remediation, binding NZD quote, and mandate-checked ordering.",
                "arguments": [
                    {"name": "part_description", "description": "Target mechanical design brief and functional dimensions", "required": true},
                    {"name": "material", "description": "Desired engineering material (e.g. 6061-T6)", "required": false},
                    {"name": "quantity", "description": "Order quantity", "required": false}
                ]
            },
            {
                "name": "fix_dfm_blockers",
                "description": "Diagnose failing DFM findings on a revision using structured 3D remediation coordinates and option.propose, preserving SolidCraft CAD feature history when present instead of uploading bare STEP.",
                "arguments": [
                    {"name": "revision", "description": "64-hex revision digest with failing DFM", "required": true},
                    {"name": "part", "description": "Optional part id to inspect SolidCraft design context", "required": false}
                ]
            }
        ]
    })
}

fn get_prompt(name: &str, args: &Map<String, Value>, role: Role) -> Result<Value, (i32, String)> {
    match name {
        DESIGN_PROMPT if args.is_empty() => Ok(design_prompt()),
        DESIGN_PROMPT => Err((-32602, "design.autonomous takes no arguments".to_owned())),
        "design_quote_and_order" => {
            let desc = args
                .get("part_description")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    (
                        -32602,
                        "Prompt argument 'part_description' is required".to_owned(),
                    )
                })?;
            let material = args
                .get("material")
                .and_then(Value::as_str)
                .unwrap_or("(choose from capabilities.get)");
            let quantity = args.get("quantity").and_then(Value::as_str).unwrap_or("1");
            let text = format!(
                "Design, verify, quote and order the following mechanical part through Lightspeed:\n\
                 - Brief: {desc}\n\
                 - Material: {material}\n\
                 - Quantity: {quantity}\n\n\
                 {AGENT_INSTRUCTIONS}"
            );
            Ok(json!({
                "description": "End-to-end Lightspeed design, DFM fix, quote and order workflow.",
                "messages": [{"role": "user", "content": {"type": "text", "text": text}}]
            }))
        }
        "fix_dfm_blockers" => {
            let revision = args
                .get("revision")
                .and_then(Value::as_str)
                .ok_or_else(|| (-32602, "Prompt argument 'revision' is required".to_owned()))?;
            let part_hint = args
                .get("part")
                .and_then(Value::as_str)
                .map(|part| format!(" (part {part})"))
                .unwrap_or_default();
            let next = if role == Role::Staff {
                "submit via design.submit with base_revisions, or send design.propose for person review"
            } else {
                "send design.propose for person review and follow design.changes for the decision"
            };
            let text = format!(
                "Revision {revision}{part_hint} has blocking DFM findings. Follow these exact steps:\n\
                 1. Run dfm.check on revision {revision} and inspect every finding's remediation (axis_origin_mm, measured_mm, limit_mm, fixes).\n\
                 2. Run option.propose on revision {revision} to compare cost/lead-time trade-offs.\n\
                 3. Call design.context on the part in your tenant to check for SolidCraft design JSON:\n\
                    - If SolidCraft design JSON is present: edit the SolidCraft design JSON directly so you preserve SolidCraft CAD feature history (sketches, extrudes, holes, fillets) instead of uploading a bare STEP file. Test each edit in memory with design.preflight (source + base={revision}) until passed=true, then {next}. Parameters, material and quantity you leave out are kept from the base, and the reply names them.\n\
                    - Only if the part has no SolidCraft design source (bare STEP upload): update the STEP geometry or material, upload the new STEP file with file.attach, call revision.create with parent={revision}, and re-run geometry.inspect, requirements.check, and dfm.check until passed=true."
            );
            Ok(json!({
                "description": "Diagnose and remediate blocking DFM findings while preserving SolidCraft CAD feature history when present.",
                "messages": [{"role": "user", "content": {"type": "text", "text": text}}]
            }))
        }
        _ => Err((-32602, format!("Unknown prompt: {name}"))),
    }
}

/// The whole reply to a well-formed `tools/list`, from the list written out
/// once; `None` for any other message, which [`handle_request`] answers.
pub(crate) fn tool_list_reply(identity: &Identity, request: &Value) -> Option<Vec<u8>> {
    let id = request
        .get("id")
        .filter(|id| id.is_string() || id.is_i64() || id.is_u64())?;
    let plain = request["method"] == "tools/list"
        && request["jsonrpc"] == "2.0"
        && request.get("params").is_none_or(Value::is_object);
    plain.then(|| {
        let mut reply = format!("{{\"id\":{id},\"jsonrpc\":\"2.0\",\"result\":").into_bytes();
        reply.extend_from_slice(tool_list(identity.role()));
        reply.push(b'}');
        reply
    })
}

/// Handles one MCP JSON-RPC 2.0 message. Shared between stdio (`lsh serve-mcp`)
/// and Streamable HTTP (`POST /mcp` on `lsh serve-http`).
pub fn handle_request(
    hub: &Hub,
    identity: &Identity,
    request: &Value,
) -> io::Result<Option<Value>> {
    handle_scoped_request(hub, identity, request, None)
}

fn handle_scoped_request(
    hub: &Hub,
    identity: &Identity,
    request: &Value,
    scope: Option<&Scope<'_>>,
) -> io::Result<Option<Value>> {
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
        // Notifications (including notifications/initialized) produce no response.
        return Ok(None);
    };
    if scope.is_some()
        && !matches!(
            method,
            "initialize" | "ping" | "tools/list" | "tools/call" | "prompts/list" | "prompts/get"
        )
    {
        return Ok(Some(error(id, -32601, "Method not found")));
    }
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
            json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": if scope.is_some() { json!({"tools": {}, "prompts": {}}) } else { json!({
                    "tools": {},
                    "resources": {},
                    "prompts": {}
                }) },
                "serverInfo": {
                    "name": "lightspeed-harness",
                    "version": env!("CARGO_PKG_VERSION")
                },
                "instructions": match scope {
                    Some(Scope::Workspace(_)) => design_instructions().to_owned(),
                    Some(Scope::Request(_)) => format!("Work only on the pinned Design request.\n\n{}", design_instructions()),
                    None => format!("{AGENT_INSTRUCTIONS}\n\nFor Design proposal tasks:\n{}", design_instructions()),
                },
            })
        }
        "ping" => json!({}),
        "tools/list" => {
            let mut tools = tools_for(identity.role());
            if let (Some(_), Some(tools)) = (scope, tools.as_array_mut()) {
                tools.retain(|tool| {
                    tool["name"]
                        .as_str()
                        .is_some_and(|name| DESIGN_TOOLS.contains(&name))
                });
                if matches!(scope, Some(Scope::Workspace(_))) {
                    tools.push(json!({
                        "name": "design.active",
                        "description": "Discover the saved parts and revisions currently open for agent edits in the Mac Design tab.",
                        "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false}
                    }));
                }
            }
            json!({"tools": tools})
        }
        "tools/call" => {
            let Some(name) = params.get("name").and_then(Value::as_str) else {
                return Ok(Some(error(id, -32602, "Tool name must be a string")));
            };
            let empty = json!({});
            let arguments = match params.get("arguments") {
                None | Some(Value::Null) => &empty,
                Some(value) => value,
            };
            let resolved;
            let arguments = if let Some(scope) = scope {
                let designs = scope.open_designs();
                if name == "design.active" && matches!(scope, Scope::Workspace(_)) {
                    if arguments.as_object().is_none_or(|args| !args.is_empty()) {
                        return Ok(Some(error(id, -32602, "design.active takes no arguments")));
                    }
                    let targets: Vec<_> = designs
                        .iter()
                        .map(|design| json!({"part": design.part, "revision": design.revision}))
                        .collect();
                    let structured = json!({"targets": targets});
                    return Ok(Some(json!({"jsonrpc": "2.0", "id": id, "result": {
                        "content": [{"type": "text", "text": structured.to_string()}],
                        "structuredContent": structured
                    }})));
                }
                if matches!(scope, Scope::Workspace(_))
                    && name == "design.changes"
                    && arguments.get("part").is_none()
                    && (arguments.get("cursor").is_some()
                        || arguments["after_seq"].as_u64().is_some_and(|seq| seq > 0))
                {
                    return Ok(Some(error(
                        id,
                        -32602,
                        "Continuing design.changes requires the same explicit part as the initial read. Start at after_seq 0 for another part.",
                    )));
                }
                resolved = scope.resolve_arguments(&designs, name, arguments);
                let arguments = resolved.as_ref().unwrap_or(arguments);
                if !scope.permits(&designs, name, arguments) {
                    return Ok(Some(error(
                        id,
                        -32602,
                        match scope {
                            Scope::Request(_) => "Tool or arguments are outside the pinned Design request",
                            Scope::Workspace(_) => "Tool or arguments are outside the open Design revisions. Call design.active to discover targets.",
                        },
                    )));
                }
                arguments
            } else {
                arguments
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
            let structured = serde_json::to_value(&tool_result)?;
            json!({
                "content": [{"type": "text", "text": serde_json::to_string(&tool_result)?}],
                "structuredContent": structured,
                "isError": !tool_result.ok,
            })
        }
        "resources/list" => resources_list(),
        "resources/read" => {
            let Some(uri) = params.get("uri").and_then(Value::as_str) else {
                return Ok(Some(error(id, -32602, "Resource uri must be a string")));
            };
            match read_resource(hub, identity, uri) {
                Ok(res) => res,
                Err((code, msg)) => return Ok(Some(error(id, code, &msg))),
            }
        }
        "prompts/list" if scope.is_some() => json!({
            "prompts": [{"name": DESIGN_PROMPT, "description": "Develop a checked Design proposal autonomously.", "arguments": []}]
        }),
        "prompts/list" => prompts_list(),
        "prompts/get" => {
            let Some(name) = params.get("name").and_then(Value::as_str) else {
                return Ok(Some(error(id, -32602, "Prompt name must be a string")));
            };
            if scope.is_some() && name != DESIGN_PROMPT {
                return Ok(Some(error(id, -32602, "Unknown prompt")));
            }
            let empty_args = Map::new();
            let args = match params.get("arguments") {
                None | Some(Value::Null) => &empty_args,
                Some(Value::Object(map)) => map,
                Some(_) => {
                    return Ok(Some(error(
                        id,
                        -32602,
                        "Prompt arguments must be an object",
                    )))
                }
            };
            match get_prompt(name, args, identity.role()) {
                Ok(res) => res,
                Err((code, msg)) => return Ok(Some(error(id, code, &msg))),
            }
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
        serve_with_limit(&hub, &identity, &mut cursor, &mut out, max_bytes, None).unwrap();
        String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    /// The list sent from the bytes written once is the reply
    /// [`handle_request`] gives, and any other message is left to it.
    #[test]
    fn the_tool_list_written_once_is_the_same_reply() {
        let dir = tempfile::tempdir().unwrap();
        let hub = Hub::open(dir.path());
        let name = || {
            (
                TenantId::parse("buyer").unwrap(),
                ActorId::parse("agent").unwrap(),
            )
        };
        let identity = Identity::new(name().0, name().1);
        for identity in [identity.clone(), Identity::staff(name().0, name().1)] {
            for id in [json!(7), json!("a \"quoted\" id")] {
                let request = json!({ "jsonrpc": "2.0", "id": id, "method": "tools/list" });
                let sent = tool_list_reply(&identity, &request).unwrap();
                let sent: Value = serde_json::from_slice(&sent).unwrap();
                let built = handle_request(&hub, &identity, &request).unwrap().unwrap();
                assert_eq!(sent, built);
            }
        }
        for other in [
            json!({ "jsonrpc": "2.0", "method": "tools/list" }),
            json!({ "jsonrpc": "2.0", "id": null, "method": "tools/list" }),
            json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": [] }),
            json!({ "jsonrpc": "1.0", "id": 1, "method": "tools/list" }),
            json!({ "jsonrpc": "2.0", "id": 1, "method": "ping" }),
        ] {
            assert!(tool_list_reply(&identity, &other).is_none(), "{other}");
        }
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
