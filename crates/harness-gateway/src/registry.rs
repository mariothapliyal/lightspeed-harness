use std::collections::BTreeMap;
use std::sync::OnceLock;

use base64::{engine::general_purpose::STANDARD, Engine};
use harness_core::requirement::{RequirementContent, Source};
use harness_core::{ActorId, Command, Context, Digest, Hub, PartId, Role, TenantId, ToolResult};
use serde_json::{json, Map, Value};

/// Who a call runs as. It comes only from a credential or from the server's
/// start-up flags, never from a request.
#[derive(Clone)]
pub struct Identity {
    tenant: TenantId,
    actor: ActorId,
    role: Role,
}

impl Identity {
    /// A customer identity: the role every credential had before staff existed.
    pub fn new(tenant: TenantId, actor: ActorId) -> Self {
        Self {
            tenant,
            actor,
            role: Role::Customer,
        }
    }

    /// A Lightspeed staff identity, which may also use the staff-only tools.
    pub fn staff(tenant: TenantId, actor: ActorId) -> Self {
        Self {
            tenant,
            actor,
            role: Role::Staff,
        }
    }

    pub fn role(&self) -> Role {
        self.role
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum CallError {
    UnknownTool,
    InvalidArguments(String),
    /// A fault in the gateway itself, not in the caller's request.
    Internal(String),
}

/// The tools a customer may use, in registry order.
pub fn tools() -> Value {
    tools_for(Role::Customer)
}

/// The tools a role may use, in registry order. Nothing else is listed.
pub fn tools_for(role: Role) -> Value {
    Value::Array(
        visible(role)
            .map(|tool| {
                json!({
                    "name": tool.name,
                    "description": tool.description,
                    "inputSchema": tool.schema,
                })
            })
            .collect(),
    )
}

/// Every tool in the registry as (tool name, hub command name, staff only).
pub fn registered() -> Vec<(&'static str, &'static str, bool)> {
    registry()
        .iter()
        .map(|tool| (tool.name, tool.hub_name, tool.audience == Audience::Staff))
        .collect()
}

fn visible(role: Role) -> impl Iterator<Item = &'static Tool> {
    registry()
        .iter()
        .filter(move |tool| tool.audience.allows(role))
}

pub fn call(
    hub: &Hub,
    identity: &Identity,
    name: &str,
    arguments: &Value,
) -> Result<ToolResult, CallError> {
    // A tool the caller may not use is answered exactly as one that does not
    // exist, before its arguments are read.
    let tool = visible(identity.role)
        .find(|tool| tool.name == name)
        .ok_or(CallError::UnknownTool)?;
    if identity.role == Role::Staff {
        // A named person decides through `lsh` on the hub, never through
        // the gateway. Checked on every call: the policy can change.
        match hub.is_approver(&identity.tenant, &identity.actor) {
            Ok(false) => {}
            Ok(true) => {
                return Ok(ToolResult::refusal(
                    format!(
                        "Refused: {} is a declared approver of tenant {}, and named-person identities do not act through the gateway.",
                        identity.actor, identity.tenant
                    ),
                    "Use a staff identity that is not named in the sourcing policy, or run the command with lsh on the hub as the named person.",
                ))
            }
            Err(error) => {
                return Ok(ToolResult::refusal(
                    format!("Refused: the tenant's sourcing policy could not be read: {error}"),
                    "Run lsh verify on the hub to find the fault. Nothing was changed.",
                ))
            }
        }
    }
    let args = Args::new(arguments, &tool.schema)?;
    let command = (tool.command)(&args, &identity.actor)?;
    runs_its_command(tool, &command)?;
    let mut result = hub.execute(
        &Context {
            tenant: identity.tenant.clone(),
            actor: identity.actor.clone(),
            role: identity.role,
            run: None,
        },
        command,
    );
    for text in result
        .recovery_hint
        .iter_mut()
        .chain(&mut result.next_actions)
    {
        *text = guidance(text, identity.role);
    }
    Ok(result)
}

/// The registry's hub names are the boundary the docs and tests state; a
/// tool may run only the hub command it names. A mismatch is a fault in the
/// registry, not in the caller's arguments.
fn runs_its_command(tool: &Tool, command: &Command) -> Result<(), CallError> {
    if command.kind() == tool.hub_name {
        Ok(())
    } else {
        Err(CallError::Internal(format!(
            "Tool {} does not run {}",
            tool.name, tool.hub_name
        )))
    }
}

/// What staff guidance says in place of a hub command that is not a tool.
const NOT_A_TOOL: &str = "a command run outside the gateway";

/// Rewrites hub command names in guidance to the tool names the caller sees.
/// For a customer it also rewords steps that only a person may take. For
/// staff, a hub command that is not one of the caller's tools is not named.
fn guidance(text: &str, role: Role) -> String {
    let text = if role == Role::Customer {
        customer_wording(text)
    } else {
        text.to_owned()
    };
    let tool_char = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '.';
    text.split_inclusive(|c| !tool_char(c)).fold(
        String::with_capacity(text.len()),
        |mut guidance, segment| {
            // A full stop that ends a sentence is not part of the name.
            let word = segment
                .trim_end_matches(|c| !tool_char(c))
                .trim_end_matches('.');
            let name = match visible(role).find(|tool| tool.hub_name == word) {
                Some(tool) => tool.name,
                None if role == Role::Staff && Command::is_known_kind(word) => NOT_A_TOOL,
                None => word,
            };
            guidance.push_str(name);
            guidance.push_str(&segment[word.len()..]);
            guidance
        },
    )
}

fn customer_wording(text: &str) -> String {
    text.replace(
        "Tie requirements to features with confirm_requirement",
        "Ask a person to tie requirements to features",
    )
    .replace(" with confirm_requirement", "")
    .replace("run declare_machine_profile", "declare a machine profile")
    .replace("run declare_price_book", "declare a price book")
    .replace(
        "Run verify to see what was recorded",
        "Ask staff to check what was recorded",
    )
}

pub(crate) type ArgsResult<T> = Result<T, CallError>;
type BuildCommand = fn(&Args<'_>, &ActorId) -> ArgsResult<Command>;

/// Who may see and call a tool.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Audience {
    Everyone,
    Staff,
}

impl Audience {
    fn allows(self, role: Role) -> bool {
        self == Audience::Everyone || role == Role::Staff
    }
}

pub(crate) struct Tool {
    pub(crate) name: &'static str,
    pub(crate) hub_name: &'static str,
    pub(crate) description: &'static str,
    pub(crate) audience: Audience,
    pub(crate) schema: Value,
    pub(crate) command: BuildCommand,
}

pub(crate) struct Args<'a>(pub(crate) &'a Map<String, Value>);

pub(crate) fn invalid(message: impl std::fmt::Display) -> CallError {
    CallError::InvalidArguments(message.to_string())
}

impl<'a> Args<'a> {
    pub(crate) fn new(value: &'a Value, schema: &Value) -> ArgsResult<Self> {
        let args = value
            .as_object()
            .ok_or_else(|| invalid("arguments must be a JSON object"))?;
        if let Some(extra) = args
            .keys()
            .find(|key| schema["properties"].get(key.as_str()).is_none())
        {
            return Err(invalid(format!("Unknown argument {extra:?}")));
        }
        Ok(Self(args))
    }

    pub(crate) fn value(&self, key: &str) -> ArgsResult<&'a Value> {
        self.0
            .get(key)
            .ok_or_else(|| invalid(format!("Missing argument {key:?}")))
    }

    pub(crate) fn maybe_text(&self, key: &str) -> ArgsResult<Option<&'a str>> {
        self.0
            .get(key)
            .map(|value| {
                value
                    .as_str()
                    .ok_or_else(|| invalid(format!("Argument {key:?} must be a string")))
            })
            .transpose()
    }

    pub(crate) fn text(&self, key: &str) -> ArgsResult<&'a str> {
        self.maybe_text(key)?
            .ok_or_else(|| invalid(format!("Missing argument {key:?}")))
    }

    fn part(&self) -> ArgsResult<PartId> {
        PartId::parse(self.text("part")?).map_err(invalid)
    }

    pub(crate) fn digest(&self, key: &str) -> ArgsResult<Digest> {
        Digest::parse(self.text(key)?).map_err(invalid)
    }

    pub(crate) fn quantity(&self) -> ArgsResult<Option<u32>> {
        self.0
            .get("quantity")
            .map(|value| {
                value
                    .as_u64()
                    .and_then(|n| u32::try_from(n).ok())
                    .filter(|&n| n > 0)
                    .ok_or_else(|| {
                        invalid("Argument 'quantity' must be an integer from 1 to 4294967295")
                    })
            })
            .transpose()
    }

    /// A file sent as standard padded base64. Each transport's request size
    /// limit bounds it; nothing else does.
    pub(crate) fn bytes(&self, key: &str) -> ArgsResult<Vec<u8>> {
        decode(key, self.text(key)?)
    }
}

pub(crate) fn decode(key: &str, text: &str) -> ArgsResult<Vec<u8>> {
    STANDARD
        .decode(text)
        .map_err(|_| invalid(format!("Argument {key:?} must be standard padded base64")))
}

pub(crate) fn schema(fields: &[(&str, Value, bool)]) -> Value {
    let properties: Map<_, _> = fields
        .iter()
        .map(|(name, kind, _)| ((*name).to_owned(), kind.clone()))
        .collect();
    let required: Vec<_> = fields
        .iter()
        .filter(|(_, _, required)| *required)
        .map(|(name, _, _)| name)
        .collect();
    json!({"type": "object", "properties": properties, "required": required, "additionalProperties": false})
}

fn requirement_schema() -> Value {
    let length = || {
        json!({
            "type": "object",
            "properties": {"value": {"type": "number"}, "unit": {"type": "string"}},
            "required": ["value", "unit"],
        })
    };
    let variant = |kind, fields: &[(&str, Value)]| {
        let mut properties = Map::from_iter(
            fields
                .iter()
                .map(|(name, kind)| ((*name).to_owned(), kind.clone())),
        );
        properties.insert("kind".to_owned(), json!({"const": kind}));
        let required: Vec<_> = properties.keys().collect();
        json!({"type": "object", "properties": properties, "required": required})
    };
    json!({"oneOf": [
        variant("dimension", &[("nominal", length()), ("upper", length()), ("lower", length())]),
        variant("surface_finish", &[("ra_max", length())]),
        variant("thread", &[("designation", json!({"type": "string"}))]),
        variant("material", &[("spec", json!({"type": "string"}))]),
        variant("quantity", &[("count", json!({"type": "integer", "minimum": 1, "maximum": u32::MAX}))]),
        variant("note", &[("text", json!({"type": "string"}))]),
    ]})
}

fn source_schema() -> Value {
    json!({"oneOf": [
        schema(&[("from", json!({"const": "stated"}), true), ("text", json!({"type": "string"}), true)]),
        schema(&[
            ("from", json!({"const": "artifact"}), true),
            ("artifact", json!({"type": "string", "pattern": "^[0-9a-f]{64}$"}), true),
            ("start", json!({"type": "integer", "minimum": 0}), true),
            ("end", json!({"type": "integer", "minimum": 0}), true),
            ("excerpt", json!({"type": "string"}), true),
        ])
    ]})
}

fn add_requirement(args: &Args<'_>, actor: &ActorId) -> ArgsResult<Command> {
    let source_value = args.value("source")?;
    let source_schema = source_schema();
    let source = match source_value.get("from").and_then(Value::as_str) {
        Some("stated") => {
            let source = Args::new(source_value, &source_schema["oneOf"][0])?;
            Source::Stated {
                by: actor.clone(),
                text: source.text("text")?.to_owned(),
            }
        }
        Some("artifact") => {
            Args::new(source_value, &source_schema["oneOf"][1])?;
            serde_json::from_value(source_value.clone()).map_err(invalid)?
        }
        _ => return Err(invalid("Source must be stated or artifact")),
    };
    Ok(Command::AddRequirement {
        content: RequirementContent {
            part: args.part()?,
            feature: args.maybe_text("feature")?.map(str::to_owned),
            requirement: serde_json::from_value(args.value("requirement")?.clone())
                .map_err(invalid)?,
            source,
        },
    })
}

fn registry() -> &'static [Tool] {
    static TOOLS: OnceLock<Vec<Tool>> = OnceLock::new();
    TOOLS.get_or_init(|| {
        let tool = |name, hub_name, description, fields: &[(&str, Value, bool)], command| Tool {
            name,
            hub_name,
            description,
            audience: Audience::Everyone,
            schema: schema(fields),
            command,
        };
        use field::{count, digest, name, rev, text};
        let mut tools = vec![
            tool(
                "capabilities.get",
                "get_capabilities",
                "List declared shop machine profiles and materials.",
                &[],
                |_, _| Ok(Command::GetCapabilities),
            ),
            tool(
                "part.create",
                "create_part",
                "Create a part in the caller's tenant.",
                &[("part", name(), true), ("name", text(), true)],
                |a, _| {
                    Ok(Command::CreatePart {
                        part: a.part()?,
                        name: a.text("name")?.to_owned(),
                    })
                },
            ),
            tool(
                "file.attach",
                "add_artifact",
                "Attach a file as standard padded base64.",
                &[
                    (
                        "bytes_base64",
                        json!({"type": "string", "contentEncoding": "base64"}),
                        true,
                    ),
                    ("media_type", text(), true),
                    ("name", text(), false),
                ],
                |a, _| {
                    Ok(Command::AddArtifact {
                        bytes: a.bytes("bytes_base64")?,
                        media_type: a.text("media_type")?.to_owned(),
                        name: a.maybe_text("name")?.map(str::to_owned),
                    })
                },
            ),
            tool(
                "revision.create",
                "create_revision",
                "Create an immutable part revision using attached files.",
                &[
                    ("part", name(), true),
                    ("parent", digest(), false),
                    (
                        "artifacts",
                        json!({"type": "object", "additionalProperties": digest()}),
                        true,
                    ),
                    ("material", text(), false),
                    ("quantity", count(), false),
                    (
                        "units",
                        json!({"type": "object", "additionalProperties": text()}),
                        false,
                    ),
                ],
                |a, _| {
                    Ok(Command::CreateRevision {
                        part: a.part()?,
                        parent: a
                            .maybe_text("parent")?
                            .map(Digest::parse)
                            .transpose()
                            .map_err(invalid)?,
                        artifacts: serde_json::from_value(a.value("artifacts")?.clone())
                            .map_err(invalid)?,
                        material: a.maybe_text("material")?.map(str::to_owned),
                        quantity: a.quantity()?,
                        units: a
                            .0
                            .get("units")
                            .map(|v| serde_json::from_value(v.clone()))
                            .transpose()
                            .map_err(invalid)?
                            .unwrap_or_else(BTreeMap::new),
                    })
                },
            ),
            tool(
                "requirement.add",
                "add_requirement",
                "Record a sourced requirement as an unconfirmed claim.",
                &[
                    ("part", name(), true),
                    ("feature", text(), false),
                    ("requirement", requirement_schema(), true),
                    ("source", source_schema(), true),
                ],
                add_requirement,
            ),
            tool(
                "question.answer",
                "answer_question",
                "Record an answer to an open question.",
                &[("question", digest(), true), ("answer", text(), true)],
                |a, _| {
                    Ok(Command::AnswerQuestion {
                        question: a.digest("question")?,
                        answer: a.text("answer")?.to_owned(),
                    })
                },
            ),
            tool(
                "geometry.inspect",
                "inspect_geometry",
                "Inspect and measure a revision; primary role defaults to geometry.",
                &[
                    ("revision", digest(), true),
                    ("role", text(), false),
                    ("cross_check", text(), false),
                ],
                |a, _| {
                    Ok(Command::InspectGeometry {
                        revision: a.digest("revision")?,
                        role: a.maybe_text("role")?.unwrap_or("geometry").to_owned(),
                        cross_check: a.maybe_text("cross_check")?.map(str::to_owned),
                    })
                },
            ),
            tool(
                "geometry.summary",
                "summarize_geometry",
                "Read the revision's latest geometry inspection.",
                &rev(),
                |a, _| {
                    Ok(Command::SummarizeGeometry {
                        revision: a.digest("revision")?,
                    })
                },
            ),
            tool(
                "requirements.check",
                "check_requirements",
                "Check a revision against the part's requirements.",
                &rev(),
                |a, _| {
                    Ok(Command::CheckRequirements {
                        revision: a.digest("revision")?,
                    })
                },
            ),
            tool(
                "dfm.check",
                "check_dfm",
                "Check a revision against declared shop machine profiles.",
                &rev(),
                |a, _| {
                    Ok(Command::CheckDfm {
                        revision: a.digest("revision")?,
                    })
                },
            ),
            tool(
                "option.propose",
                "propose_options",
                "Propose changes for DFM findings with estimated cost effects.",
                &rev(),
                |a, _| {
                    Ok(Command::ProposeOptions {
                        revision: a.digest("revision")?,
                    })
                },
            ),
            tool(
                "quote.request",
                "request_quote",
                "Request a quote for a checked revision.",
                &[("revision", digest(), true), ("quantity", count(), false)],
                |a, _| {
                    Ok(Command::RequestQuote {
                        revision: a.digest("revision")?,
                        quantity: a.quantity()?,
                    })
                },
            ),
            tool(
                "quote.get",
                "get_quote",
                "Read a quote and its current validity status.",
                &[("quote", digest(), true)],
                |a, _| {
                    Ok(Command::GetQuote {
                        quote: a.digest("quote")?,
                    })
                },
            ),
            tool(
                "quote.compare",
                "compare_quotes",
                "Compare two quotes line by line (B minus A).",
                &[("a", digest(), true), ("b", digest(), true)],
                |a, _| {
                    Ok(Command::CompareQuotes {
                        a: a.digest("a")?,
                        b: a.digest("b")?,
                    })
                },
            ),
        ];
        tools.extend(crate::product_tools::tools());
        tools
    })
}

/// Argument schemas shared by every tool list.
pub(crate) mod field {
    use serde_json::{json, Value};

    pub(crate) fn text() -> Value {
        json!({"type": "string"})
    }

    pub(crate) fn name() -> Value {
        json!({"type": "string", "pattern": "^[a-z0-9_-]{1,64}$"})
    }

    pub(crate) fn digest() -> Value {
        json!({"type": "string", "pattern": "^[0-9a-f]{64}$"})
    }

    pub(crate) fn count() -> Value {
        json!({"type": "integer", "minimum": 1, "maximum": u32::MAX})
    }

    /// The one `revision` argument most tools take.
    pub(crate) fn rev() -> [(&'static str, Value, bool); 1] {
        [("revision", digest(), true)]
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[test]
    fn a_tool_that_builds_another_command_is_a_server_fault() {
        let wrong = Tool {
            name: "product.create",
            hub_name: "product.create",
            description: "",
            audience: Audience::Staff,
            schema: schema(&[]),
            command: |_, _| Ok(Command::GetCapabilities),
        };
        let command = Command::GetCapabilities;
        match runs_its_command(&wrong, &command) {
            Err(CallError::Internal(message)) => {
                assert!(message.contains("does not run product.create"), "{message}");
            }
            other => panic!("{other:?}"),
        }
        let right = registry()
            .iter()
            .find(|tool| tool.hub_name == "get_capabilities")
            .unwrap();
        assert_eq!(runs_its_command(right, &command), Ok(()));
    }
}
