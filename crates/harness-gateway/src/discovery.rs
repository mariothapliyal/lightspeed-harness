//! Public, zero-secret agent discovery, OpenAPI 3.1.0 specification, `/llms.txt`
//! quickstart guide, public shop capabilities, and health/readiness probes.
//!
//! Nothing in this module ever touches a customer tenant or exposes internal
//! pricing rates.

use harness_core::{ActorId, Command, Context, Hub, Role};
use serde_json::{json, Map, Value};

use crate::mcp::PROTOCOL_VERSION;
use crate::tools;

/// Crisp operational brief returned in MCP `initialize.instructions` and
/// embedded in discovery endpoints so fresh agents convert without hand-holding.
pub const AGENT_INSTRUCTIONS: &str = concat!(
    "Lightspeed Manufacturing Harness (customer-agnostic CNC quoting & ordering).\n",
    "Workflow:\n",
    "1. Discover shop limits first: call capabilities.get (machine travel in mm, supported materials, cutting tool diameters & reaches, lead-time schedule) and mandate.get (autonomous spending limit).\n",
    "2. Create part & upload STEP geometry (ISO 10303-21, mm, standard padded base64): part.create -> file.attach (media_type='model/step') -> revision.create (artifacts={'geometry': digest}, material, quantity).\n",
    "3. Inspect & check manufacturability: geometry.inspect -> dfm.check (also run requirements.check if explicit requirements were declared on the part).\n",
    "4. If dfm.check fails (passed=false): read each finding's reason and structured remediation (3D axis_origin_mm, measured_mm vs limit_mm, and exact fixes: widen_hole, shorten_hole, convert_to_through_hole, shrink_axis, change_material). Optionally call option.propose for cost deltas. Modify the CAD geometry or material, upload a new file, call revision.create with parent=<prev_revision>, and re-run geometry.inspect -> dfm.check.\n",
    "5. Quote: call quote.request (returns binding NZD price ex GST + GST + incl GST, plus real queue-aware lead time in business days; supports service_tier='standard' or 'expedite').\n",
    "6. Order: call order.intent with quote, a unique idempotency_key, delivery details, and optional evidence_level ('finished_part_only', 'inspection_report', 'full_traceability').\n",
    "   - If mandate_evaluation.covered is true: call order.confirm to place the order autonomously.\n",
    "   - If mandate_evaluation.covered is false: call handoff.request so an authorised person can review and confirm.\n",
    "7. Track: call order.get or order.list (with updated_after_ms cursor) for production milestones, shop hold feedback, and dispatch tracking."
);

/// Canonical step-by-step workflow DAG published in discovery manifests.
pub fn workflow_steps() -> Value {
    json!([
        {"step": 1, "tool": "capabilities.get", "purpose": "Read declared machine travel (mm), tool diameters/reaches, materials, lead-time schedule, and live queue load."},
        {"step": 2, "tool": "mandate.get", "purpose": "Check your tenant's active autonomous spending mandate and limits."},
        {"step": 3, "tool": "part.create", "purpose": "Create a named part record in your tenant."},
        {"step": 4, "tool": "file.attach", "purpose": "Upload STEP (model/step) geometry as standard padded base64."},
        {"step": 5, "tool": "revision.create", "purpose": "Bind uploaded geometry, material, and quantity into an immutable revision (include parent when revising)."},
        {"step": 6, "tool": "geometry.inspect", "purpose": "Measure exact B-rep bounding box, volume, and cylindrical hole features."},
        {"step": 7, "tool": "dfm.check", "purpose": "Check manufacturability against shop machines; read structured remediation (3D coordinates + exact fixes) on any blocker."},
        {"step": 8, "tool": "option.propose", "purpose": "Optional: estimate cost deltas for DFM fixes before revising CAD."},
        {"step": 9, "tool": "requirements.check", "purpose": "Required only when explicit requirements are recorded on the part; verifies all confirmed requirements and open questions."},
        {"step": 10, "tool": "quote.request", "purpose": "Get a hash-bound NZD quote (ex GST first, incl GST alongside) with live queue-aware lead time."},
        {"step": 11, "tool": "order.intent", "purpose": "Accept a valid quote idempotently with delivery details and evidence level."},
        {"step": 12, "tool": "order.confirm", "purpose": "Confirm and queue the order when covered by a spending mandate; otherwise call handoff.request."},
        {"step": 13, "tool": "order.get", "purpose": "Track shop milestones (scheduled, in_production, quality_check, dispatched, delivered) and tracking numbers."}
    ])
}

/// Public read-only view of shop capabilities (profiles, tools, materials,
/// lead-time schedule, and aggregated queue load). Never touches any customer tenant.
pub fn public_capabilities(hub: &Hub) -> Result<Value, (u16, String)> {
    let Some(shop) = hub.shop() else {
        return Err((503, "No shop is configured on this server.".to_owned()));
    };
    let actor = ActorId::parse("public").map_err(|e| {
        (
            500,
            format!("Failed to construct public reader identity: {e}"),
        )
    })?;
    let ctx = Context {
        tenant: shop.clone(),
        actor,
        role: Role::Customer,
        run: None,
    };
    let result = hub
        .try_execute(&ctx, Command::GetCapabilities)
        .map_err(|e| (500, format!("Failed to read shop capabilities: {e}")))?;
    if !result.ok {
        return Err((503, result.summary));
    }
    Ok(json!({
        "service": "lightspeed-harness",
        "version": env!("CARGO_PKG_VERSION"),
        "profiles": result.metadata.get("profiles").cloned().unwrap_or_else(|| json!([])),
        "materials": result.metadata.get("materials").cloned().unwrap_or_else(|| json!([])),
        "lead_time_schedule": result.metadata.get("lead_time_schedule").cloned().unwrap_or(Value::Null),
        "active_queue_micro_minutes_by_profile": result.metadata.get("active_queue_micro_minutes_by_profile").cloned().unwrap_or_else(|| json!({})),
    }))
}

/// Health probe payload (`GET /healthz`).
pub fn healthz() -> Value {
    json!({
        "status": "ok",
        "service": "lightspeed-harness",
        "version": env!("CARGO_PKG_VERSION"),
        "protocol_version": PROTOCOL_VERSION,
    })
}

/// Readiness probe (`GET /readyz`): verifies shop is configured with at least one
/// machine profile and a price book. Returns `(http_status, body)`.
pub fn readyz(hub: &Hub) -> (u16, Value) {
    let Some(shop) = hub.shop() else {
        return (
            503,
            json!({
                "ready": false,
                "reason": "No shop tenant configured.",
                "shop_configured": false,
            }),
        );
    };
    match hub.state(shop) {
        Ok(state) => {
            let profiles = state.machine_profiles.len();
            let has_price_book = state.price_book.is_some();
            let ready = profiles > 0 && has_price_book;
            let status = if ready { 200 } else { 503 };
            (
                status,
                json!({
                    "ready": ready,
                    "shop_configured": true,
                    "machine_profiles": profiles,
                    "price_book_declared": has_price_book,
                    "active_queued_orders": state
                        .orders
                        .shop_queue
                        .values()
                        .filter(|e| e.status.occupies_queue())
                        .count(),
                }),
            )
        }
        Err(err) => (
            500,
            json!({
                "ready": false,
                "reason": format!("Shop state unreadable: {err}"),
            }),
        ),
    }
}

fn endpoint(base: Option<&str>, path: &str) -> String {
    match base {
        Some(url) => format!("{}{path}", url.trim_end_matches('/')),
        None => path.to_owned(),
    }
}

/// Machine-readable discovery manifest served at `/.well-known/mcp.json`,
/// `/.well-known/agent-card.json`, and `/v1/discovery`.
pub fn well_known_manifest(hub: &Hub, public_url: Option<&str>) -> Value {
    let caps_summary = match public_capabilities(hub) {
        Ok(caps) => json!({
            "ready": true,
            "profile_count": caps["profiles"].as_array().map_or(0, Vec::len),
            "materials": caps["materials"],
            "lead_times_enabled": !caps["lead_time_schedule"].is_null(),
        }),
        Err(_) => json!({
            "ready": false,
            "profile_count": 0,
            "materials": [],
            "lead_times_enabled": false,
        }),
    };
    let tool_names: Vec<String> = tools()
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|t| t["name"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();

    json!({
        "schema_version": "lightspeed.discovery.v1",
        "name": "Lightspeed Manufacturing Harness",
        "serverInfo": {
            "name": "lightspeed-harness",
            "version": env!("CARGO_PKG_VERSION"),
        },
        "description": "Deterministic CNC machining DFM verification, instant NZD quoting (ex GST & incl GST), real queue-aware lead times, and idempotent ordering for AI agents and humans through one contract.",
        "protocolVersion": PROTOCOL_VERSION,
        "authentication": {
            "type": "http_bearer",
            "header": "Authorization",
            "scheme": "Bearer",
            "note": "Bearer token binds tenant, actor and role; discovery endpoints and /v1/capabilities are public."
        },
        "transports": {
            "mcp_streamable_http": {
                "url": endpoint(public_url, "/mcp"),
                "method": "POST",
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": ["tools", "resources", "prompts"]
            },
            "http_tools": {
                "list_url": endpoint(public_url, "/v1/tools"),
                "call_url_template": endpoint(public_url, "/v1/tools/{name}"),
                "openapi_url": endpoint(public_url, "/v1/openapi.json")
            },
            "mcp_stdio": {
                "command": "lsh",
                "args": ["serve-mcp"]
            }
        },
        "endpoints": {
            "healthz": endpoint(public_url, "/healthz"),
            "readyz": endpoint(public_url, "/readyz"),
            "capabilities": endpoint(public_url, "/v1/capabilities"),
            "openapi": endpoint(public_url, "/v1/openapi.json"),
            "llms_txt": endpoint(public_url, "/llms.txt"),
            "mcp": endpoint(public_url, "/mcp"),
            "tools": endpoint(public_url, "/v1/tools")
        },
        "shop": caps_summary,
        "tools": tool_names,
        "workflow": workflow_steps(),
        "instructions": AGENT_INSTRUCTIONS,
    })
}

/// Full OpenAPI 3.1.0 specification dynamically generated from the canonical
/// customer tool registry so schemas can never drift.
pub fn openapi_spec(public_url: Option<&str>) -> Value {
    let mut paths = Map::new();
    paths.insert(
        "/healthz".to_owned(),
        json!({
            "get": {
                "operationId": "healthz",
                "summary": "Liveness check",
                "security": [],
                "responses": { "200": { "description": "Server is alive" } }
            }
        }),
    );
    paths.insert(
        "/readyz".to_owned(),
        json!({
            "get": {
                "operationId": "readyz",
                "summary": "Shop readiness check",
                "security": [],
                "responses": {
                    "200": { "description": "Shop configured and ready to quote" },
                    "503": { "description": "Shop declarations incomplete" }
                }
            }
        }),
    );
    paths.insert(
        "/.well-known/mcp.json".to_owned(),
        json!({
            "get": {
                "operationId": "discoverMcp",
                "summary": "Machine-readable agent and MCP discovery manifest",
                "security": [],
                "responses": { "200": { "description": "Discovery manifest" } }
            }
        }),
    );
    paths.insert(
        "/v1/capabilities".to_owned(),
        json!({
            "get": {
                "operationId": "publicCapabilities",
                "summary": "Public read-only shop machines, tools, materials, lead-time policy, and queue load",
                "security": [],
                "responses": { "200": { "description": "Shop capabilities" } }
            }
        }),
    );
    paths.insert(
        "/v1/tools".to_owned(),
        json!({
            "get": {
                "operationId": "listTools",
                "summary": "List available tools and JSON schemas for the authenticated caller",
                "responses": {
                    "200": { "description": "Tool list" },
                    "401": { "description": "Authentication required" }
                }
            }
        }),
    );
    paths.insert(
        "/mcp".to_owned(),
        json!({
            "post": {
                "operationId": "mcpJsonRpc",
                "summary": "MCP 2025-06-18 Streamable HTTP JSON-RPC 2.0 endpoint (initialize, ping, tools/list, tools/call, resources/list, resources/read, prompts/list, prompts/get)",
                "requestBody": {
                    "required": true,
                    "content": {
                        "application/json": {
                            "schema": {
                                "type": "object",
                                "properties": {
                                    "jsonrpc": {"const": "2.0"},
                                    "id": {"oneOf": [{"type": "string"}, {"type": "integer"}]},
                                    "method": {"type": "string"},
                                    "params": {"type": "object"}
                                },
                                "required": ["jsonrpc", "method"]
                            }
                        }
                    }
                },
                "responses": {
                    "200": { "description": "JSON-RPC 2.0 response" },
                    "202": { "description": "Notification accepted" },
                    "401": { "description": "Authentication required" }
                }
            }
        }),
    );

    if let Some(arr) = tools().as_array() {
        for tool in arr {
            let Some(name) = tool["name"].as_str() else {
                continue;
            };
            let description = tool["description"].as_str().unwrap_or("");
            let input_schema = tool["inputSchema"].clone();
            let op_id = name.replace('.', "_");
            paths.insert(
                format!("/v1/tools/{name}"),
                json!({
                    "post": {
                        "operationId": op_id,
                        "summary": description,
                        "requestBody": {
                            "required": true,
                            "content": {
                                "application/json": {
                                    "schema": input_schema
                                }
                            }
                        },
                        "responses": {
                            "200": {
                                "description": "Structured ToolResult (check ok, summary, findings, next_actions, recovery_hint, metadata)",
                                "content": {
                                    "application/json": {
                                        "schema": { "$ref": "#/components/schemas/ToolResult" }
                                    }
                                }
                            },
                            "400": { "description": "Invalid arguments or JSON" },
                            "401": { "description": "Authentication required" },
                            "429": { "description": "Rate limit exceeded" }
                        }
                    }
                }),
            );
        }
    }

    let servers = match public_url {
        Some(url) => json!([{ "url": url.trim_end_matches('/') }]),
        None => json!([{ "url": "/" }]),
    };

    json!({
        "openapi": "3.1.0",
        "info": {
            "title": "Lightspeed Manufacturing Harness API",
            "version": env!("CARGO_PKG_VERSION"),
            "description": "Deterministic CNC DFM checking, instant NZD quoting (ex GST & incl GST), live queue-aware lead times, and mandate-governed ordering for coding/engineering agents and humans."
        },
        "servers": servers,
        "security": [{ "BearerAuth": [] }],
        "components": {
            "securitySchemes": {
                "BearerAuth": {
                    "type": "http",
                    "scheme": "bearer"
                }
            },
            "schemas": {
                "ToolResult": {
                    "type": "object",
                    "properties": {
                        "ok": { "type": "boolean" },
                        "summary": { "type": "string" },
                        "artifacts": { "type": "array", "items": { "type": "string" } },
                        "findings": { "type": "array", "items": { "type": "string" } },
                        "next_actions": { "type": "array", "items": { "type": "string" } },
                        "recovery_hint": { "type": ["string", "null"] },
                        "metadata": { "type": "object" }
                    },
                    "required": ["ok", "summary", "artifacts", "findings", "next_actions", "metadata"]
                }
            }
        },
        "paths": paths,
    })
}

/// Token-efficient `/llms.txt` guide for zero-shot coding and engineering agents.
pub fn llms_txt(hub: &Hub, public_url: Option<&str>) -> String {
    let base = public_url.unwrap_or("").trim_end_matches('/');
    let materials_line = match public_capabilities(hub) {
        Ok(caps) => {
            let mats: Vec<&str> = caps["materials"]
                .as_array()
                .map(|a| a.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            if mats.is_empty() {
                "Query /v1/capabilities for live declared materials.".to_owned()
            } else {
                format!("Declared materials: {}.", mats.join(", "))
            }
        }
        Err(_) => "Query /v1/capabilities once the shop is configured.".to_owned(),
    };
    format!(
        "# Lightspeed Manufacturing Harness\n\
         \n\
         > Deterministic CNC machining DFM verification, instant NZD quoting (ex GST & incl GST), real queue-aware lead times, and idempotent ordering over MCP and HTTP.\n\
         \n\
         ## Discovery & Public Endpoints (No Auth Required)\n\
         - Discovery manifest: {base}/.well-known/mcp.json\n\
         - OpenAPI 3.1 schema: {base}/v1/openapi.json\n\
         - Live shop capabilities: {base}/v1/capabilities\n\
         - Readiness probe: {base}/readyz\n\
         - {materials_line}\n\
         \n\
         ## Authenticated Transports (Authorization: Bearer <token>)\n\
         - MCP Streamable HTTP (protocol {PROTOCOL_VERSION}): POST {base}/mcp\n\
         - REST tool listing: GET {base}/v1/tools\n\
         - REST tool invocation: POST {base}/v1/tools/{{tool_name}}\n\
         \n\
         ## Fast Path: Design -> Fix DFM -> Quote -> Order\n\
         1. Call `capabilities.get` and `mandate.get` first so you know exact machine travels (mm), tool diameters & reaches, materials, lead times, and your autonomous spending limit.\n\
         2. Call `part.create` (`{{\"part\": \"slug\", \"name\": \"Human Name\"}}`).\n\
         3. Call `file.attach` with standard padded base64 STEP file (`\"media_type\": \"model/step\"`).\n\
         4. Call `revision.create` linking `{{\"geometry\": \"<artifact_digest>\"}}`, `material`, and `quantity` (pass `parent` for subsequent revisions).\n\
         5. Call `geometry.inspect` and `dfm.check` (also call `requirements.check` if explicit requirements were added on the part).\n\
         6. If `dfm.check` has `passed: false`, read `metadata.report.profiles.<name>.findings[*].remediation` (3D `axis_origin_mm`, `measured_mm`, `limit_mm`, and concrete `fixes`: `widen_hole`, `shorten_hole`, `convert_to_through_hole`, `shrink_axis`, `change_material`). Fix your CAD/material, upload a new revision with `parent`, and re-check.\n\
         7. Call `quote.request` (`revision`, optional `quantity`, optional `service_tier`: `standard` or `expedite`). All prices are NZD integer cents showing ex GST first with incl GST alongside, plus real business-day lead time.\n\
         8. Call `order.intent` with `quote`, a unique `idempotency_key`, `delivery` (`recipient`, `method`, `destination`), and optional `evidence_level` (`finished_part_only`, `inspection_report`, `full_traceability`).\n\
         9. If `metadata.mandate_evaluation.covered == true`, call `order.confirm` (`{{\"order\": \"<order_digest>\"}}`) to place and queue the order. If `false`, call `handoff.request` for human confirmation.\n\
         10. Track fulfillment via `order.get` or `order.list` (`updated_after_ms` cursor).\n"
    )
}
