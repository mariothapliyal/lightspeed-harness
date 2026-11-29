use std::collections::BTreeMap;
use std::sync::OnceLock;

use base64::{engine::general_purpose::STANDARD, Engine};
use harness_core::requirement::{RequirementContent, Source};
use harness_core::{ActorId, Command, Context, Digest, Hub, PartId, Role, TenantId, ToolResult};
use serde_json::{json, Map, Value};

#[derive(Clone)]
pub struct Identity {
    tenant: TenantId,
    actor: ActorId,
}

impl Identity {
    pub fn new(tenant: TenantId, actor: ActorId) -> Self {
        Self { tenant, actor }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum CallError {
    UnknownTool,
    InvalidArguments(String),
}

pub fn tools() -> Value {
    Value::Array(
        registry()
            .iter()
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

pub fn call(
    hub: &Hub,
    identity: &Identity,
    name: &str,
    arguments: &Value,
) -> Result<ToolResult, CallError> {
    let tool = registry()
        .iter()
        .find(|tool| tool.name == name)
        .ok_or(CallError::UnknownTool)?;
    let args = Args::new(arguments, &tool.schema)?;
    let command = (tool.command)(&args, &identity.actor)?;
    let mut result = hub.execute(
        &Context {
            tenant: identity.tenant.clone(),
            actor: identity.actor.clone(),
            role: Role::Customer,
            run: None,
        },
        command,
    );
    for text in result
        .recovery_hint
        .iter_mut()
        .chain(&mut result.next_actions)
    {
        *text = customer_guidance(text);
    }
    Ok(result)
}

fn customer_guidance(text: &str) -> String {
    let text = text
        .replace(
            "Tie requirements to features with confirm_requirement",
            "Ask a person to tie requirements to features",
        )
        .replace(" with confirm_requirement", "")
        .replace("run declare_machine_profile", "declare a machine profile")
        .replace("run declare_price_book", "declare a price book")
        .replace(
            "Run verify to see what was recorded",
            "Ask staff to check what was recorded",
        );
    let tool_char = |c: char| c.is_ascii_alphanumeric() || c == '_';
    text.split_inclusive(|c| !tool_char(c)).fold(
        String::with_capacity(text.len()),
        |mut guidance, segment| {
            let word = segment.trim_end_matches(|c| !tool_char(c));
            let name = registry()
                .iter()
                .find(|tool| tool.hub_name == word)
                .map_or(word, |tool| tool.name);
            guidance.push_str(name);
            guidance.push_str(&segment[word.len()..]);
            guidance
        },
    )
}

type ArgsResult<T> = Result<T, CallError>;
type BuildCommand = fn(&Args<'_>, &ActorId) -> ArgsResult<Command>;

struct Tool {
    name: &'static str,
    hub_name: &'static str,
    description: &'static str,
    schema: Value,
    command: BuildCommand,
}

struct Args<'a>(&'a Map<String, Value>);

fn invalid(message: impl std::fmt::Display) -> CallError {
    CallError::InvalidArguments(message.to_string())
}

impl<'a> Args<'a> {
    fn new(value: &'a Value, schema: &Value) -> ArgsResult<Self> {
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

    fn value(&self, key: &str) -> ArgsResult<&'a Value> {
        self.0
            .get(key)
            .ok_or_else(|| invalid(format!("Missing argument {key:?}")))
    }

    fn maybe_text(&self, key: &str) -> ArgsResult<Option<&'a str>> {
        self.0
            .get(key)
            .map(|value| {
                value
                    .as_str()
                    .ok_or_else(|| invalid(format!("Argument {key:?} must be a string")))
            })
            .transpose()
    }

    fn text(&self, key: &str) -> ArgsResult<&'a str> {
        self.maybe_text(key)?
            .ok_or_else(|| invalid(format!("Missing argument {key:?}")))
    }

    fn part(&self) -> ArgsResult<PartId> {
        PartId::parse(self.text("part")?).map_err(invalid)
    }

    fn digest(&self, key: &str) -> ArgsResult<Digest> {
        Digest::parse(self.text(key)?).map_err(invalid)
    }

    fn quantity(&self) -> ArgsResult<Option<u32>> {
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
}

fn schema(fields: &[(&str, Value, bool)]) -> Value {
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
            schema: schema(fields),
            command,
        };
        let text = || json!({"type": "string"});
        let name = || json!({"type": "string", "pattern": "^[a-z0-9_-]{1,64}$"});
        let digest = || json!({"type": "string", "pattern": "^[0-9a-f]{64}$"});
        let count = || json!({"type": "integer", "minimum": 1, "maximum": u32::MAX});
        let rev = || [("revision", digest(), true)];
        vec![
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
                        bytes: STANDARD.decode(a.text("bytes_base64")?).map_err(|_| {
                            invalid("Argument 'bytes_base64' must be standard padded base64")
                        })?,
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
        ]
    })
}
