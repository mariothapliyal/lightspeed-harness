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
    "Recommended 3-Turn Fast Path:\n",
    "1. Preflight (zero-commit, in-memory): call capabilities.get (optional) and part.preflight with base64 STEP geometry (ISO 10303-21, mm), material, and quantity. It returns geometry measurements, thin-wall/floor + hole DFM findings with 3D remediation (axis_origin_mm, measured_mm vs limit_mm, fixes: widen_hole, shorten_hole, convert_to_through_hole, shrink_axis, change_material, thicken_section), AND live NZD ex-GST/incl-GST price + business-day lead-time previews for standard and expedite tiers without writing events.\n",
    "2. Fix CAD locally if blocked and repeat part.preflight until passed=true, then call quote.submit to atomically persist the part, revision, inspection, DFM evidence, and binding NZD quote in one commit.\n",
    "3. Order: call order.intent with quote, a unique idempotency_key, delivery details, and optional evidence_level ('finished_part_only', 'inspection_report', 'full_traceability').\n",
    "   - If mandate_evaluation.covered is true: call order.confirm to place and queue the order autonomously.\n",
    "   - If mandate_evaluation.covered is false: call handoff.request so an authorised person can review and confirm.\n",
    "Granular multi-revision workflow (part.create -> file.attach -> revision.create -> geometry.inspect -> dfm.check -> quote.request) also remains available whenever explicit requirements or multi-file cross-checks are needed.\n",
    "When editing SolidCraft parts with staff design tools, call design.context, edit the SolidCraft design JSON directly to preserve CAD feature history (instead of uploading bare STEP files), dry-run with design.preflight, and commit via design.submit with base_revisions.\n",
    "Track production milestones and dispatch tracking via order.get or order.list (pass the previous response's metadata.cursor to poll for changes)."
);

/// Canonical step-by-step workflow DAG published in discovery manifests.
pub fn workflow_steps() -> Value {
    json!([
        {"step": 1, "tool": "capabilities.get", "purpose": "Read declared machine travel (mm), tool diameters/reaches, thin-section limits, materials, lead-time schedule, and live queue load."},
        {"step": 2, "tool": "mandate.get", "purpose": "Check your tenant's active autonomous spending mandate and limits."},
        {"step": 3, "tool": "part.preflight", "purpose": "Fast zero-commit in-memory CAD inspection, 3D DFM remediation (holes + thin walls/floors), and multi-tier NZD price + live lead-time preview. Iterate here until passed=true."},
        {"step": 4, "tool": "quote.submit", "purpose": "Atomically persist the passing part, STEP file, revision, inspection, DFM evidence, and binding NZD quote in one commit."},
        {"step": 5, "tool": "order.intent", "purpose": "Accept a valid quote idempotently with delivery details and evidence level."},
        {"step": 6, "tool": "order.confirm", "purpose": "Confirm and queue the order when covered by a spending mandate; otherwise call handoff.request."},
        {"step": 7, "tool": "order.get", "purpose": "Track shop milestones (scheduled, in_production, quality_check, dispatched, delivered) and tracking numbers."}
    ])
}

/// Public read-only view of shop capabilities (profiles, tools, materials,
/// lead-time schedule, and aggregated queue load). Never exposes customer records.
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
        .map_err(|_| (500, "Failed to read shop capabilities.".to_owned()))?;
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
    match hub.shop_queue_snapshot() {
        Ok(None) => (
            503,
            json!({
                "ready": false,
                "reason": "No shop tenant configured.",
                "shop_configured": false,
            }),
        ),
        Ok(Some(state)) => {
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
                        .queue_entries()
                        .filter(|e| e.status.occupies_queue())
                        .count(),
                }),
            )
        }
        Err(_) => (
            500,
            json!({
                "ready": false,
                "reason": "Shop state unreadable.",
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

/// RFC 9728 OAuth 2.0 Protected Resource Metadata (`GET /.well-known/oauth-protected-resource`)
/// used by MCP 2025-06-18 clients for automatic authorization discovery.
pub fn oauth_protected_resource(public_url: Option<&str>, allow_trial_registration: bool) -> Value {
    let resource = public_url
        .map(|u| u.trim_end_matches('/').to_owned())
        .unwrap_or_else(|| "/".to_owned());
    json!({
        "resource": resource,
        "authorization_servers": [resource],
        "bearer_methods_supported": ["header"],
        "scopes_supported": ["preflight", "quote", "order:intent"],
        "registration_endpoint": if allow_trial_registration {
            Value::String(endpoint(public_url, "/oauth/register"))
        } else {
            Value::Null
        },
        "resource_documentation": endpoint(public_url, "/llms.txt"),
    })
}

/// RFC 8414 OAuth 2.0 Authorization Server Metadata (`GET /.well-known/oauth-authorization-server`).
pub fn oauth_authorization_server(
    public_url: Option<&str>,
    allow_trial_registration: bool,
) -> Value {
    let issuer = public_url
        .map(|u| u.trim_end_matches('/').to_owned())
        .unwrap_or_else(|| "/".to_owned());
    json!({
        "issuer": issuer,
        "registration_endpoint": if allow_trial_registration {
            Value::String(endpoint(public_url, "/oauth/register"))
        } else {
            Value::Null
        },
        "trial_registration_enabled": allow_trial_registration,
        "token_endpoint_auth_methods_supported": ["none"],
        "scopes_supported": ["preflight", "quote", "order:intent"],
        "service_documentation": endpoint(public_url, "/llms.txt"),
    })
}

/// Machine-readable discovery manifest served at `/.well-known/mcp.json`,
/// `/.well-known/agent-card.json`, and `/v1/discovery`.
pub fn well_known_manifest(
    hub: &Hub,
    public_url: Option<&str>,
    allow_trial_registration: bool,
) -> Value {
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
        "description": "Deterministic CNC machining DFM verification (holes + thin walls/floors), instant NZD quoting (ex GST & incl GST), real queue-aware lead times, and idempotent ordering for AI agents and humans through one contract.",
        "protocolVersion": PROTOCOL_VERSION,
        "authentication": {
            "type": "http_bearer",
            "header": "Authorization",
            "scheme": "Bearer",
            "trial_registration_enabled": allow_trial_registration,
            "registration_endpoint": if allow_trial_registration {
                Value::String(endpoint(public_url, "/oauth/register"))
            } else {
                Value::Null
            },
            "oauth_protected_resource": endpoint(public_url, "/.well-known/oauth-protected-resource"),
            "note": if allow_trial_registration {
                "Supply a bearer token, or call POST /oauth/register for an instant isolated $0-mandate trial credential (preflight, quote, and order intent ready immediately)."
            } else {
                "Bearer token binds tenant, actor and role; discovery endpoints and /v1/capabilities are public."
            }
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
                "preflight_url": endpoint(public_url, "/v1/preflight"),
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
            "preflight": endpoint(public_url, "/v1/preflight"),
            "openapi": endpoint(public_url, "/v1/openapi.json"),
            "llms_txt": endpoint(public_url, "/llms.txt"),
            "mcp": endpoint(public_url, "/mcp"),
            "tools": endpoint(public_url, "/v1/tools"),
            "oauth_protected_resource": endpoint(public_url, "/.well-known/oauth-protected-resource"),
            "oauth_register": if allow_trial_registration {
                Value::String(endpoint(public_url, "/oauth/register"))
            } else {
                Value::Null
            }
        },
        "shop": caps_summary,
        "tools": tool_names,
        "workflow": workflow_steps(),
        "instructions": AGENT_INSTRUCTIONS,
    })
}

/// Full OpenAPI 3.1.0 specification dynamically generated from the canonical
/// customer tool registry so schemas can never drift.
pub fn openapi_spec(public_url: Option<&str>, allow_trial_registration: bool) -> Value {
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
        "/.well-known/oauth-protected-resource".to_owned(),
        json!({
            "get": {
                "operationId": "oauthProtectedResource",
                "summary": "RFC 9728 OAuth 2.1 protected resource metadata",
                "security": [],
                "responses": { "200": { "description": "Protected resource metadata" } }
            }
        }),
    );
    if allow_trial_registration {
        paths.insert(
            "/oauth/register".to_owned(),
            json!({
                "post": {
                    "operationId": "oauthDynamicRegister",
                    "summary": "RFC 7591 Dynamic Client Registration minting an instant isolated $0-mandate trial bearer token",
                    "security": [],
                    "requestBody": {
                        "required": false,
                        "content": {
                            "application/json": {
                                "schema": {
                                    "type": "object",
                                    "properties": {
                                        "client_name": {"type": "string", "maxLength": 128}
                                    }
                                }
                            }
                        }
                    },
                    "responses": {
                        "201": { "description": "Trial credential minted" },
                        "429": { "description": "Trial registration rate limit exceeded" }
                    }
                }
            }),
        );
    }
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
        "/v1/preflight".to_owned(),
        json!({
            "post": {
                "operationId": "preflightPartShortcut",
                "summary": "Zero-commit in-memory CAD preflight (alias of POST /v1/tools/part.preflight)",
                "responses": {
                    "200": { "description": "Structured ToolResult with measurements, 3D DFM remediation, and multi-tier price/lead-time preview" },
                    "401": { "description": "Authentication required" }
                }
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
            let mut input_schema = tool["inputSchema"].clone();
            let accepts_idempotency_header = matches!(name, "order.intent" | "quote.submit");
            if accepts_idempotency_header {
                if let Some(required) = input_schema["required"].as_array_mut() {
                    required.retain(|field| field != "idempotency_key");
                }
            }
            let op_id = name.replace('.', "_");
            let mut path = json!({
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
            });
            if accepts_idempotency_header {
                path["post"]["parameters"] = json!([{
                    "name": "Idempotency-Key",
                    "in": "header",
                    "required": false,
                    "description": "Supply the key here or as idempotency_key in the request body. If both are present they must match. Duplicate headers are not allowed.",
                    "schema": input_schema["properties"]["idempotency_key"]
                }]);
            }
            paths.insert(format!("/v1/tools/{name}"), path);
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
pub fn llms_txt(hub: &Hub, public_url: Option<&str>, allow_trial_registration: bool) -> String {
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
    let onboarding_line = if allow_trial_registration {
        format!(
            "- Instant self-onboarding (no human required): POST {base}/oauth/register with `{{\"client_name\": \"your-agent\"}}` to mint an isolated $0-mandate trial bearer token immediately.\n"
        )
    } else {
        String::new()
    };
    format!(
        "# Lightspeed Manufacturing Harness\n\
         \n\
         > Deterministic CNC machining DFM verification (holes + thin walls/floors), instant NZD quoting (ex GST & incl GST), real queue-aware lead times, and idempotent ordering over MCP and HTTP.\n\
         \n\
         ## Discovery & Public Endpoints (No Auth Required)\n\
         - Discovery manifest: {base}/.well-known/mcp.json\n\
         - OAuth 2.1 Protected Resource metadata: {base}/.well-known/oauth-protected-resource\n\
         - OpenAPI 3.1 schema: {base}/v1/openapi.json\n\
         - Live shop capabilities: {base}/v1/capabilities\n\
         - Readiness probe: {base}/readyz\n\
         {onboarding_line}\
         - {materials_line}\n\
         \n\
         ## Authenticated Transports (Authorization: Bearer <token>)\n\
         - MCP Streamable HTTP (protocol {PROTOCOL_VERSION}): POST {base}/mcp\n\
         - Zero-commit CAD preflight shortcut: POST {base}/v1/preflight\n\
         - REST tool listing: GET {base}/v1/tools\n\
         - REST tool invocation: POST {base}/v1/tools/{{tool_name}}\n\
         \n\
         ## 3-Turn Fast Path: Preflight -> Submit Quote -> Order\n\
         1. Call `part.preflight` (`POST {base}/v1/preflight` or tool `part.preflight`) with base64 STEP (`bytes_base64`), `material`, and `quantity`. Zero disk writes; returns 3D DFM remediation (`widen_hole`, `shorten_hole`, `convert_to_through_hole`, `shrink_axis`, `change_material`, `thicken_section`) and live NZD ex-GST / incl-GST + business-day lead-time previews.\n\
         2. Fix CAD locally if blocked and repeat `part.preflight` until `passed: true`, then call `quote.submit` to atomically record the part, revision, inspection, DFM evidence, and binding NZD quote in one commit.\n\
         3. Call `order.intent` with `quote`, a unique `idempotency_key`, `delivery` (`recipient`, `method`, `destination`), and optional `evidence_level`. If `metadata.mandate_evaluation.covered == true`, call `order.confirm`; otherwise call `handoff.request` for human confirmation.\n"
    )
}
