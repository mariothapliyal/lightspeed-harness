use std::collections::BTreeMap;
use std::sync::OnceLock;

use base64::{engine::general_purpose::STANDARD, Engine};
use harness_core::hub::refusal as hub_refusal;
use harness_core::order::{
    validate_idempotency_key, DeliveryDetails, EvidenceLevel, HandoffContent, OrderCommand,
    OrderStatus,
};
use harness_core::requirement::{RequirementContent, Source};
use harness_core::shop::ServiceTier;
use harness_core::{
    ActorId, Command, Context, Digest, Error, Hub, PartId, Role, TenantId, ToolResult,
};
use serde_json::{json, Map, Value};

#[path = "tool_output.rs"]
mod output;

/// Maximum raw artifact size returned inline by `artifact.get` (4 MiB).
const MAX_INLINE_ARTIFACT_BYTES: usize = 4 * 1024 * 1024;

/// Who a call runs as. It comes only from a credential or from the server's
/// start-up flags, never from a request.
#[derive(Clone)]
pub struct Identity {
    tenant: TenantId,
    actor: ActorId,
    role: Role,
    /// The most the tenant may have stored, in bytes, before a call that
    /// writes is refused. `None`: no limit.
    storage_quota: Option<u64>,
}

impl Identity {
    /// A customer identity: the role every credential had before staff existed.
    pub fn new(tenant: TenantId, actor: ActorId) -> Self {
        Self {
            tenant,
            actor,
            role: Role::Customer,
            storage_quota: None,
        }
    }

    /// A Lightspeed staff identity, which may also use the staff-only tools.
    pub fn staff(tenant: TenantId, actor: ActorId) -> Self {
        Self {
            tenant,
            actor,
            role: Role::Staff,
            storage_quota: None,
        }
    }

    /// The same identity, whose calls that write are refused once its
    /// tenant has stored `bytes`. A call is checked before it runs, so one
    /// call can take the tenant past the limit; the next is refused.
    pub fn with_storage_quota(mut self, bytes: u64) -> Self {
        self.storage_quota = Some(bytes);
        self
    }

    pub fn tenant(&self) -> &TenantId {
        &self.tenant
    }

    pub fn actor(&self) -> &ActorId {
        &self.actor
    }

    pub fn role(&self) -> Role {
        self.role
    }
}

#[derive(Debug, PartialEq)]
pub enum CallError {
    UnknownTool,
    InvalidArguments(String),
    /// A storage or corruption fault in the hub, answered as a server error
    /// with the hub's refusal.
    Internal(Box<ToolResult>),
    /// A fault in the gateway itself, not in the caller's request.
    Fault(String),
}

/// Whether a role may call a tool of this name. A tool the role may not use
/// is answered exactly as one that does not exist.
pub fn has_tool(role: Role, name: &str) -> bool {
    visible(role).any(|tool| tool.name == name)
}

/// The tools a customer may use, in registry order.
pub fn tools() -> Value {
    tools_for(Role::Customer)
}

fn tool_annotations(tool: &Tool) -> Value {
    let read_only =
        matches!(tool.action, ToolAction::Read(_)) || Command::is_read_only_kind(tool.hub_name);
    let idempotent = read_only
        || matches!(
            tool.name,
            "file.attach"
                | "quote.submit"
                | "order.intent"
                | "order.confirm"
                | "order.cancel"
                | "handoff.request"
                | "dfm.check"
                | "requirements.check"
                | "option.propose"
        );
    let destructive = matches!(tool.name, "order.cancel");
    json!({
        "readOnlyHint": read_only,
        "idempotentHint": idempotent,
        "destructiveHint": destructive,
        "openWorldHint": false,
    })
}

fn build_tools_json(role: Role) -> Value {
    Value::Array(
        visible(role)
            .map(|tool| {
                json!({
                    "name": tool.name,
                    "description": tool.description,
                    "inputSchema": tool.schema,
                    "outputSchema": output::tool_result(tool.name),
                    "annotations": tool_annotations(tool),
                })
            })
            .collect(),
    )
}

/// The tools a role may use, in registry order, pre-cached for zero-rebuild reads.
pub fn tools_for(role: Role) -> Value {
    static CUSTOMER_TOOLS: OnceLock<Value> = OnceLock::new();
    static STAFF_TOOLS: OnceLock<Value> = OnceLock::new();
    match role {
        Role::Customer => CUSTOMER_TOOLS
            .get_or_init(|| build_tools_json(Role::Customer))
            .clone(),
        Role::Staff => STAFF_TOOLS
            .get_or_init(|| build_tools_json(Role::Staff))
            .clone(),
    }
}

/// `{"tools": [...]}` for a role, as the bytes that are sent. Written out
/// once: every agent asks for the list first, and it is by far the largest
/// thing the server says.
pub(crate) fn tool_list(role: Role) -> &'static [u8] {
    static CUSTOMER_LIST: OnceLock<Vec<u8>> = OnceLock::new();
    static STAFF_LIST: OnceLock<Vec<u8>> = OnceLock::new();
    match role {
        Role::Customer => &CUSTOMER_LIST,
        Role::Staff => &STAFF_LIST,
    }
    .get_or_init(|| json!({ "tools": tools_for(role) }).to_string().into_bytes())
}

/// Every tool in the registry as (tool name, hub command name, staff only).
/// A read-only tool runs no hub command; its hub name is empty.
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

fn is_storage_error(error: &Error) -> bool {
    matches!(
        error,
        Error::DamagedLog { .. }
            | Error::DamagedArtifact { .. }
            | Error::Io(_)
            | Error::ShopQueueProjection(_)
    )
}

fn map_hub_result(result: harness_core::Result<ToolResult>) -> Result<ToolResult, CallError> {
    match result {
        Ok(result) => Ok(result),
        Err(error) if is_storage_error(&error) => {
            Err(CallError::Internal(Box::new(hub_refusal(&error))))
        }
        Err(error) => Ok(hub_refusal(&error)),
    }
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
        // A named person decides through `lsh` on the hub, never with a
        // staff credential on the gateway. Checked here before the arguments are read, and again
        // by the hub under the tenant lock, so a policy declared between the
        // two cannot let one call through.
        match hub.is_approver(&identity.tenant, &identity.actor) {
            Ok(false) => {}
            Ok(true) => {
                return Ok(Hub::gateway_approver_refusal(
                    &identity.tenant,
                    &identity.actor,
                ))
            }
            Err(error) => {
                return Err(CallError::Internal(Box::new(ToolResult::refusal(
                    format!("Refused: the tenant's sourcing policy could not be read: {error}"),
                    "Run lsh verify on the hub to find the fault. Nothing was changed.",
                ))))
            }
        }
    }
    let args = Args::new(arguments, &tool.schema)?;
    let mut result = match tool.action {
        ToolAction::Command(build) => {
            let command = build(&args, &identity.actor)?;
            runs_its_command(tool, &command)?;
            let context = Context {
                tenant: identity.tenant.clone(),
                actor: identity.actor.clone(),
                role: identity.role,
                run: None,
            };
            if identity.storage_quota.is_none() || command.is_read_only() {
                map_hub_result(hub.try_execute_via_gateway(&context, command))?
            } else {
                // One write at a time: each sees what the one before it
                // stored, so together they pass the limit by at most one
                // request's body, however many arrive at once.
                match hub.in_turn(&identity.tenant, || {
                    if let Some(refused) = over_quota(hub, identity)? {
                        return Ok(refused);
                    }
                    map_hub_result(hub.try_execute_via_gateway(&context, command))
                }) {
                    Ok(done) => done?,
                    Err(error) => return Err(CallError::Fault(error.to_string())),
                }
            }
        }
        ToolAction::Read(read) => map_hub_result(read(hub, identity, &args)?)?,
    };
    rewrite_guidance(&mut result, identity.role);
    Ok(result)
}

fn rewrite_guidance(result: &mut ToolResult, role: Role) {
    result.summary = guidance(&result.summary, role);
    for text in result
        .findings
        .iter_mut()
        .chain(result.recovery_hint.iter_mut())
        .chain(&mut result.next_actions)
    {
        *text = guidance(text, role);
    }
}

/// The registry's hub names are the boundary the docs and tests state; a
/// tool may run only the hub command it names. A mismatch is a fault in the
/// registry, not in the caller's arguments.
fn runs_its_command(tool: &Tool, command: &Command) -> Result<(), CallError> {
    if command.kind() == tool.hub_name {
        Ok(())
    } else {
        Err(CallError::Fault(format!(
            "Tool {} does not run {}",
            tool.name, tool.hub_name
        )))
    }
}

/// A refusal when the caller's tenant has stored as much as its identity's
/// quota allows.
fn over_quota(hub: &Hub, identity: &Identity) -> Result<Option<ToolResult>, CallError> {
    let Some(quota) = identity.storage_quota else {
        return Ok(None);
    };
    match hub.stored_bytes(&identity.tenant) {
        Ok(stored) if stored >= quota => Ok(Some(ToolResult::refusal(
            format!(
                "Refused: this tenant has stored {stored} bytes, which reaches its limit of {quota} bytes. Nothing was changed."
            ),
            "Tools that only read still work. Ask Lightspeed for a full account to store more.",
        ))),
        Ok(_) => Ok(None),
        Err(error) => Err(CallError::Internal(Box::new(ToolResult::refusal(
            format!("Refused: the tenant's stored size could not be read: {error}"),
            "This is a fault on the server, not in the request. Nothing was changed.",
        )))),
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
            let name = match visible(role)
                .find(|tool| !tool.hub_name.is_empty() && tool.hub_name == word)
            {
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
    .replace("before saving with design.submit", "before sending a proposal with design.propose")
    .replace(
        "Call design.submit with the edited SolidCraft source and base_revisions to record a new revision while preserving CAD feature history.",
        "Apply any preflight parameter overrides directly in the SolidCraft source and rerun design.preflight without overrides. Then call design.propose with that source and the current base for a named person to review.",
    )
    .replace(
        "Run verify to see what was recorded",
        "Ask staff to check what was recorded",
    )
}

pub(crate) type ArgsResult<T> = Result<T, CallError>;
type BuildCommand = fn(&Args<'_>, &ActorId) -> ArgsResult<Command>;
type ReadHandler = fn(&Hub, &Identity, &Args<'_>) -> ArgsResult<harness_core::Result<ToolResult>>;

pub(crate) enum ToolAction {
    Command(BuildCommand),
    Read(ReadHandler),
}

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
    pub(crate) action: ToolAction,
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

    fn maybe_bool(&self, key: &str) -> ArgsResult<Option<bool>> {
        self.0
            .get(key)
            .map(|value| {
                value
                    .as_bool()
                    .ok_or_else(|| invalid(format!("Argument {key:?} must be a boolean")))
            })
            .transpose()
    }

    pub(crate) fn text(&self, key: &str) -> ArgsResult<&'a str> {
        self.maybe_text(key)?
            .ok_or_else(|| invalid(format!("Missing argument {key:?}")))
    }

    fn idempotency_key(&self) -> ArgsResult<String> {
        let key = self.text("idempotency_key")?;
        validate_idempotency_key(key).map_err(invalid)?;
        Ok(key.to_owned())
    }

    fn bounded_text(&self, key: &str, max: usize) -> ArgsResult<String> {
        let value = self.text(key)?;
        if value.trim().is_empty() || value.len() > max {
            return Err(invalid(format!(
                "Argument {key:?} must be nonblank and at most {max} UTF-8 bytes"
            )));
        }
        Ok(value.to_owned())
    }

    fn part(&self) -> ArgsResult<PartId> {
        PartId::parse(self.text("part")?).map_err(invalid)
    }

    fn maybe_part(&self) -> ArgsResult<Option<PartId>> {
        self.maybe_text("part")?
            .map(|text| PartId::parse(text).map_err(invalid))
            .transpose()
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
            "properties": {
                "value": {"type": "number"},
                "unit": {"type": "string", "enum": ["um", "mm", "cm", "m", "in", "ft"]},
            },
            "required": ["value", "unit"],
            "additionalProperties": false,
        })
    };
    let variant = |kind, fields: &[(&str, Value, bool)]| {
        let mut all = Vec::with_capacity(fields.len() + 1);
        all.push(("kind", json!({"const": kind}), true));
        all.extend_from_slice(fields);
        schema(&all)
    };
    json!({"oneOf": [
        variant("dimension", &[
            ("nominal", length(), true),
            ("upper", length(), true),
            ("lower", length(), true),
            ("measure", json!({"type": "string", "enum": ["diameter", "length"]}), false),
        ]),
        variant("surface_finish", &[("ra_max", length(), true)]),
        variant("thread", &[("designation", json!({"type": "string"}), true)]),
        variant("material", &[("spec", json!({"type": "string"}), true)]),
        variant("quantity", &[("count", json!({"type": "integer", "minimum": 1, "maximum": u32::MAX}), true)]),
        variant("note", &[("text", json!({"type": "string"}), true)]),
    ]})
}

fn source_schema(recorded: bool) -> Value {
    let mut stated = vec![
        ("from", json!({"const": "stated"}), true),
        ("text", field::text(), true),
    ];
    if recorded {
        stated.push(("by", field::name(), true));
    }
    json!({"oneOf": [
        schema(&stated),
        schema(&[
            ("from", json!({"const": "artifact"}), true),
            ("artifact", json!({"type": "string", "pattern": "^[0-9a-f]{64}$"}), true),
            ("start", json!({"type": "integer", "minimum": 0}), true),
            ("end", json!({"type": "integer", "minimum": 0}), true),
            ("excerpt", json!({"type": "string"}), true),
        ])
    ]})
}

fn delivery_schema(method_required: bool) -> Value {
    use harness_core::order::{MAX_DESTINATION_LEN, MAX_REFERENCE_LEN};
    use harness_core::state::MAX_FIELD_LEN;
    let optional_text = |max| {
        let text = field::bounded_text(max);
        if method_required {
            text
        } else {
            json!({"anyOf": [text, {"type": "null"}]})
        }
    };
    schema(&[
        ("recipient", field::bounded_text(MAX_FIELD_LEN), true),
        (
            "method",
            json!({"type": "string", "enum": ["courier", "pickup", "freight"], "default": "courier"}),
            method_required,
        ),
        (
            "destination",
            field::bounded_text(MAX_DESTINATION_LEN),
            true,
        ),
        (
            "customer_reference",
            optional_text(MAX_REFERENCE_LEN),
            false,
        ),
        ("notes", optional_text(MAX_FIELD_LEN * 4), false),
    ])
}

fn add_requirement(args: &Args<'_>, actor: &ActorId) -> ArgsResult<Command> {
    let source_value = args.value("source")?;
    let source_schema = source_schema(false);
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

fn part_list(
    hub: &Hub,
    identity: &Identity,
    _args: &Args<'_>,
) -> ArgsResult<harness_core::Result<ToolResult>> {
    Ok((|| {
        let state = hub.state(&identity.tenant)?;
        let parts: Vec<Value> = state
            .parts
            .iter()
            .map(|(id, part)| {
                json!({
                    "part": id,
                    "name": part.name,
                    "revisions": part.revisions,
                })
            })
            .collect();
        Ok(ToolResult::success(format!("Found {} parts.", parts.len())).meta("parts", parts))
    })())
}

fn part_get(
    hub: &Hub,
    identity: &Identity,
    args: &Args<'_>,
) -> ArgsResult<harness_core::Result<ToolResult>> {
    let part_id = args.part()?;
    Ok((|| {
        let state = hub.state(&identity.tenant)?;
        let part = state
            .parts
            .get(&part_id)
            .ok_or_else(|| Error::not_found("part", &part_id))?;
        let revisions: Vec<Value> = part
            .revisions
            .iter()
            .filter_map(|digest| {
                state.revisions.get(digest).map(|rev| {
                    json!({
                        "revision": digest,
                        "content": rev,
                    })
                })
            })
            .collect();
        Ok(
            ToolResult::success(format!("Part {part_id} ({}).", part.name))
                .meta("part", part_id.as_str())
                .meta("name", part.name.as_str())
                .meta("revisions", revisions),
        )
    })())
}

fn question_list(
    hub: &Hub,
    identity: &Identity,
    args: &Args<'_>,
) -> ArgsResult<harness_core::Result<ToolResult>> {
    let part_filter = args.maybe_part()?;
    let open_only = args.maybe_bool("open_only")?.unwrap_or(false);
    Ok((|| {
        let state = hub.state(&identity.tenant)?;
        let questions: Vec<Value> = state
            .questions
            .iter()
            .filter(|(_, record)| {
                part_filter
                    .as_ref()
                    .is_none_or(|part| &record.content.part == part)
                    && (!open_only || record.answer.is_none())
            })
            .map(|(digest, record)| {
                json!({
                    "question": digest,
                    "part": record.content.part,
                    "text": record.content.text,
                    "source": record.content.source,
                    "answer": record.answer,
                })
            })
            .collect();
        Ok(
            ToolResult::success(format!("Found {} questions.", questions.len()))
                .meta("questions", questions),
        )
    })())
}

fn requirement_list(
    hub: &Hub,
    identity: &Identity,
    args: &Args<'_>,
) -> ArgsResult<harness_core::Result<ToolResult>> {
    let part_filter = args.maybe_part()?;
    Ok((|| {
        let state = hub.state(&identity.tenant)?;
        let requirements: Vec<Value> = state
            .requirements
            .iter()
            .filter(|(_, record)| {
                part_filter
                    .as_ref()
                    .is_none_or(|part| &record.content.part == part)
            })
            .map(|(digest, record)| {
                json!({
                    "requirement": digest,
                    "part": record.content.part,
                    "feature": record.feature,
                    "confirmed_by": record.confirmed_by,
                    "requirement_kind": record.content.requirement,
                    "source": record.content.source,
                })
            })
            .collect();
        let withdrawn: Vec<Value> = state
            .withdrawn_requirements
            .iter()
            .filter(|(_, taken)| {
                part_filter
                    .as_ref()
                    .is_none_or(|part| &taken.record.content.part == part)
            })
            .map(|(digest, taken)| {
                json!({
                    "requirement": digest,
                    "part": taken.record.content.part,
                    "requirement_kind": taken.record.content.requirement,
                    "withdrawn_by": taken.withdrawn_by,
                    "withdrawn_at_ms": taken.withdrawn_at_ms,
                    "reason": taken.reason,
                })
            })
            .collect();
        Ok(
            ToolResult::success(format!("Found {} requirements.", requirements.len()))
                .meta("requirements", requirements)
                .meta("withdrawn", withdrawn),
        )
    })())
}

fn quote_list(
    hub: &Hub,
    identity: &Identity,
    args: &Args<'_>,
) -> ArgsResult<harness_core::Result<ToolResult>> {
    let part_filter = args.maybe_part()?;
    Ok((|| {
        let state = hub.state(&identity.tenant)?;
        let quotes: Vec<Value> = state
            .quotes
            .iter()
            .filter_map(|(digest, content)| {
                let part = state
                    .revisions
                    .get(&content.revision)
                    .map(|rev| rev.part.clone());
                if let Some(wanted) = &part_filter {
                    if part.as_ref() != Some(wanted) {
                        return None;
                    }
                }
                Some(json!({
                    "quote": digest,
                    "part": part,
                    "revision": content.revision,
                    "quantity": content.price.quantity,
                    "profile_name": content.profile_name,
                    "currency": content.price.currency,
                    "total_ex_gst_cents": content.price.total.ex_gst_cents,
                    "total_incl_gst_cents": content.price.total.incl_gst_cents,
                    "expires_at_ms": content.expires_at_ms,
                }))
            })
            .collect();
        Ok(ToolResult::success(format!("Found {} quotes.", quotes.len())).meta("quotes", quotes))
    })())
}

fn artifact_get(
    hub: &Hub,
    identity: &Identity,
    args: &Args<'_>,
) -> ArgsResult<harness_core::Result<ToolResult>> {
    let digest = args.digest("artifact")?;
    Ok((|| {
        let state = hub.state(&identity.tenant)?;
        let info = state
            .artifacts
            .get(&digest)
            .ok_or_else(|| Error::not_found("artifact", &digest))?;
        if info.size as usize > MAX_INLINE_ARTIFACT_BYTES {
            return Ok(ToolResult::refusal(
                format!(
                    "Artifact {digest} is {} bytes, above the {} byte inline limit.",
                    info.size, MAX_INLINE_ARTIFACT_BYTES
                ),
                "Inspect the artifact through a tool or fetch it directly via the staff CLI.",
            ));
        }
        let bytes = hub.artifact(&identity.tenant, &digest)?;
        Ok(
            ToolResult::success(format!("Read artifact {digest} ({} bytes).", bytes.len()))
                .artifact(digest.clone())
                .meta("artifact", digest.as_str())
                .meta("media_type", info.media_type.as_str())
                .meta("name", info.name.as_deref())
                .meta("size", info.size)
                .meta("bytes_base64", STANDARD.encode(&bytes)),
        )
    })())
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
            action: ToolAction::Command(command),
        };
        let reader = |name, description, fields: &[(&str, Value, bool)], read| Tool {
            name,
            hub_name: "",
            description,
            audience: Audience::Everyone,
            schema: schema(fields),
            action: ToolAction::Read(read),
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
            reader(
                "part.list",
                "List parts recorded in the caller's tenant.",
                &[],
                part_list,
            ),
            reader(
                "part.get",
                "Read one part and its revisions in the caller's tenant.",
                &[("part", name(), true)],
                part_get,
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
            reader(
                "artifact.get",
                "Read a stored artifact's metadata and base64 bytes (up to 4 MiB).",
                &[("artifact", digest(), true)],
                artifact_get,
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
                        json!({"type": "object", "minProperties": 1, "maxProperties": harness_core::state::MAX_REVISION_ARTIFACTS, "additionalProperties": digest()}),
                        true,
                    ),
                    ("material", text(), false),
                    ("quantity", count(), false),
                    (
                        "units",
                        json!({"type": "object", "additionalProperties": field::unit()}),
                        false,
                    ),
                ],
                |a, _| {
                    let artifacts: BTreeMap<String, Digest> =
                        serde_json::from_value(a.value("artifacts")?.clone()).map_err(invalid)?;
                    if artifacts.is_empty() || artifacts.len() > harness_core::state::MAX_REVISION_ARTIFACTS {
                        return Err(invalid(format!(
                            "Argument 'artifacts' must have 1 to {} entries",
                            harness_core::state::MAX_REVISION_ARTIFACTS
                        )));
                    }
                    Ok(Command::CreateRevision {
                        part: a.part()?,
                        parent: a
                            .maybe_text("parent")?
                            .map(Digest::parse)
                            .transpose()
                            .map_err(invalid)?,
                        artifacts,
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
                    ("source", source_schema(false), true),
                ],
                add_requirement,
            ),
            tool(
                "requirement.withdraw",
                "withdraw_requirement",
                "Take back a requirement nobody has confirmed, saying why. Staff withdraw a confirmed one.",
                &[("requirement", digest(), true), ("reason", text(), true)],
                |a, _| {
                    Ok(Command::WithdrawRequirement {
                        requirement: a.digest("requirement")?,
                        reason: a.text("reason")?.to_owned(),
                    })
                },
            ),
            reader(
                "requirement.list",
                "List requirements recorded in the caller's tenant, and those withdrawn, optionally filtered by part.",
                &[("part", name(), false)],
                requirement_list,
            ),
            reader(
                "question.list",
                "List questions recorded in the caller's tenant, optionally filtered by part or open status.",
                &[
                    ("part", name(), false),
                    ("open_only", json!({"type": "boolean"}), false),
                ],
                question_list,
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
                "part.preflight",
                "preflight_part",
                "Zero-commit in-memory CAD preflight: inspect STEP geometry, run DFM with 3D remediation (holes + thin walls/floors), and preview NZD prices and live queue-aware lead times for standard and expedite tiers without writing events.",
                &[
                    (
                        "bytes_base64",
                        json!({"type": "string", "contentEncoding": "base64"}),
                        true,
                    ),
                    ("media_type", text(), false),
                    ("material", text(), true),
                    ("quantity", count(), true),
                    ("unit", field::unit(), false),
                ],
                |a, _| {
                    let declared_unit = a
                        .maybe_text("unit")?
                        .map(|u| serde_json::from_value(Value::String(u.to_owned())))
                        .transpose()
                        .map_err(invalid)?;
                    let quantity = a
                        .quantity()?
                        .ok_or_else(|| invalid("quantity is required"))?;
                    Ok(Command::PreflightPart {
                        bytes: a.bytes("bytes_base64")?,
                        media_type: a.maybe_text("media_type")?.unwrap_or("model/step").to_owned(),
                        material: a.text("material")?.to_owned(),
                        quantity,
                        declared_unit,
                    })
                },
            ),
            tool(
                "quote.submit",
                "submit_quote",
                "Single-commit atomic CAD submission. Retry the same tenant-local idempotency key and payload to recover the original quote; use a new key for a new submission. Writes nothing if blocked.",
                &[
                    ("idempotency_key", field::idempotency_key(), true),
                    ("part", name(), true),
                    ("name", text(), false),
                    (
                        "bytes_base64",
                        json!({"type": "string", "contentEncoding": "base64"}),
                        true,
                    ),
                    ("media_type", text(), false),
                    ("file_name", text(), false),
                    ("material", text(), true),
                    ("quantity", count(), true),
                    ("unit", field::unit(), false),
                    (
                        "service_tier",
                        json!({"type": "string", "enum": ["standard", "expedite"]}),
                        false,
                    ),
                ],
                |a, _| {
                    let declared_unit = a
                        .maybe_text("unit")?
                        .map(|u| serde_json::from_value(Value::String(u.to_owned())))
                        .transpose()
                        .map_err(invalid)?;
                    let service_tier = a
                        .maybe_text("service_tier")?
                        .map(|t| match t {
                            "standard" => Ok(ServiceTier::Standard),
                            "expedite" => Ok(ServiceTier::Expedite),
                            _ => Err(invalid("service_tier must be 'standard' or 'expedite'")),
                        })
                        .transpose()?;
                    let quantity = a
                        .quantity()?
                        .ok_or_else(|| invalid("quantity is required"))?;
                    Ok(Command::SubmitQuote {
                        idempotency_key: a.idempotency_key()?,
                        part: a.part()?,
                        name: a.maybe_text("name")?.map(str::to_owned),
                        bytes: a.bytes("bytes_base64")?,
                        media_type: a.maybe_text("media_type")?.unwrap_or("model/step").to_owned(),
                        file_name: a.maybe_text("file_name")?.map(str::to_owned),
                        material: a.text("material")?.to_owned(),
                        quantity,
                        declared_unit,
                        service_tier,
                    })
                },
            ),
            tool(
                "quote.request",
                "request_quote",
                "Request a binding NZD price (ex GST and incl GST) and lead-time quote for a checked revision.",
                &[
                    ("revision", digest(), true),
                    ("quantity", count(), false),
                    (
                        "service_tier",
                        json!({"type": "string", "enum": ["standard", "expedite"]}),
                        false,
                    ),
                ],
                |a, _| {
                    let service_tier = a
                        .maybe_text("service_tier")?
                        .map(|t| match t {
                            "standard" => Ok(ServiceTier::Standard),
                            "expedite" => Ok(ServiceTier::Expedite),
                            _ => Err(invalid("service_tier must be 'standard' or 'expedite'")),
                        })
                        .transpose()?;
                    Ok(Command::RequestQuote {
                        revision: a.digest("revision")?,
                        quantity: a.quantity()?,
                        service_tier,
                    })
                },
            ),
            reader(
                "quote.list",
                "List quotes recorded in the caller's tenant, optionally filtered by part.",
                &[("part", name(), false)],
                quote_list,
            ),
            tool(
                "quote.get",
                "get_quote",
                "Read a quote, its lead time, and its current validity status.",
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
            tool(
                "mandate.get",
                "order.mandate",
                "Read the caller tenant's active autonomous spending mandate and ordering limits.",
                &[],
                |_, _| Ok(Command::Order(OrderCommand::GetMandate)),
            ),
            tool(
                "order.intent",
                "order.intent",
                "Accept a valid quote as an idempotent ordering intent and check mandate coverage.",
                &[
                    ("quote", digest(), true),
                    ("idempotency_key", field::idempotency_key(), true),
                    ("delivery", delivery_schema(false), true),
                    (
                        "evidence_level",
                        json!({
                            "type": "string",
                            "enum": ["finished_part_only", "inspection_report", "full_traceability"]
                        }),
                        false,
                    ),
                    (
                        "repeat",
                        json!({"type": "boolean", "description": "Order the same quote again on purpose. Without it a second order of one quote is refused."}),
                        false,
                    ),
                ],
                |a, _| {
                    let delivery: DeliveryDetails =
                        serde_json::from_value(a.value("delivery")?.clone()).map_err(invalid)?;
                    delivery.validate().map_err(invalid)?;
                    let evidence_level = a
                        .maybe_text("evidence_level")?
                        .map(EvidenceLevel::parse)
                        .transpose()
                        .map_err(invalid)?
                        .unwrap_or_default();
                    Ok(Command::Order(OrderCommand::RecordIntent {
                        quote: a.digest("quote")?,
                        idempotency_key: a.idempotency_key()?,
                        delivery,
                        repeat: a.maybe_bool("repeat")?.unwrap_or(false),
                        evidence_level,
                    }))
                },
            ),
            tool(
                "order.confirm",
                "order.confirm",
                "Confirm a recorded order intent (succeeds autonomously only when covered by an active spending mandate).",
                &[("order", digest(), true)],
                |a, _| {
                    Ok(Command::Order(OrderCommand::Confirm {
                        order: a.digest("order")?,
                    }))
                },
            ),
            tool(
                "order.cancel",
                "order.cancel",
                "Cancel an order before production begins.",
                &[("order", digest(), true), ("reason", field::bounded_text(harness_core::state::MAX_FIELD_LEN * 4), true)],
                |a, _| {
                    Ok(Command::Order(OrderCommand::Cancel {
                        order: a.digest("order")?,
                        reason: a.bounded_text("reason", harness_core::state::MAX_FIELD_LEN * 4)?,
                    }))
                },
            ),
            tool(
                "order.get",
                "order.get",
                "Read full order status, price, lead time, fulfillment milestones, shop hold notes and dispatch tracking.",
                &[("order", digest(), true)],
                |a, _| {
                    Ok(Command::Order(OrderCommand::Get {
                        order: a.digest("order")?,
                    }))
                },
            ),
            tool(
                "order.list",
                "order.list",
                "List orders in the caller's tenant with optional part and status filters. Pass the opaque cursor from a previous response to poll for changes using the same filters.",
                &[
                    ("part", name(), false),
                    (
                        "status",
                        output::order_status(),
                        false,
                    ),
                    (
                        "cursor",
                        json!({"type": "string", "description": "Opaque metadata.cursor from the previous order.list response for this tenant."}),
                        false,
                    ),
                ],
                |a, _| {
                    let status = a
                        .maybe_text("status")?
                        .map(OrderStatus::parse)
                        .transpose()
                        .map_err(invalid)?;
                    Ok(Command::Order(OrderCommand::List {
                        part: a.maybe_part()?,
                        status,
                        cursor: a.maybe_text("cursor")?.map(str::to_owned),
                    }))
                },
            ),
            tool(
                "handoff.request",
                "handoff.request",
                "Record a structured human handoff or approval escalation with linked part/revision/quote/order context.",
                &[
                    ("topic", field::bounded_text(harness_core::order::MAX_TOPIC_LEN), true),
                    ("summary", field::bounded_text(harness_core::state::MAX_FIELD_LEN * 4), true),
                    ("part", name(), false),
                    ("revision", digest(), false),
                    ("quote", digest(), false),
                    ("order", digest(), false),
                ],
                |a, _| {
                    let maybe_digest = |k: &str| -> ArgsResult<Option<Digest>> {
                        a.maybe_text(k)?
                            .map(Digest::parse)
                            .transpose()
                            .map_err(invalid)
                    };
                    Ok(Command::Order(OrderCommand::RequestHandoff {
                        content: HandoffContent {
                            topic: a.bounded_text("topic", harness_core::order::MAX_TOPIC_LEN)?,
                            summary: a.bounded_text("summary", harness_core::state::MAX_FIELD_LEN * 4)?,
                            part: a.maybe_part()?,
                            revision: maybe_digest("revision")?,
                            quote: maybe_digest("quote")?,
                            order: maybe_digest("order")?,
                        },
                    }))
                },
            ),
            tool(
                "handoff.list",
                "handoff.list",
                "List recorded human handoff requests and their resolutions in the caller's tenant.",
                &[("open_only", json!({"type": "boolean"}), false)],
                |a, _| {
                    Ok(Command::Order(OrderCommand::ListHandoffs {
                        open_only: a.maybe_bool("open_only")?.unwrap_or(false),
                    }))
                },
            ),
        ];
        tools.extend(crate::product_tools::tools());
        tools.sort_by_key(|tool| tool.audience == Audience::Staff);
        tools
    })
}

/// Argument schemas shared by every tool list.
pub(crate) mod field {
    use serde_json::{json, Value};

    pub(crate) fn text() -> Value {
        json!({"type": "string"})
    }

    pub(super) fn bounded_text(max: usize) -> Value {
        json!({"type": "string", "minLength": 1, "maxLength": max, "pattern": "\\S", "description": format!("Nonblank; at most {max} UTF-8 bytes."), "x-maxUtf8Bytes": max})
    }

    pub(super) fn idempotency_key() -> Value {
        json!({"type": "string", "minLength": 1, "maxLength": harness_core::order::MAX_IDEMPOTENCY_KEY_LEN, "pattern": "^[!-~]+$", "description": "Tenant-local key made of visible ASCII characters; whitespace is not permitted."})
    }

    pub(super) fn unit() -> Value {
        json!({"type": "string", "enum": harness_core::LengthUnit::ALL})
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
            action: ToolAction::Command(|_, _| Ok(Command::GetCapabilities)),
        };
        let command = Command::GetCapabilities;
        match runs_its_command(&wrong, &command) {
            Err(CallError::Fault(message)) => {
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

    #[test]
    fn requirement_schema_exposes_dimension_measure_and_unit_enum() {
        let all = tools();
        let req_tool = all
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "requirement.add")
            .unwrap();
        let dim = &req_tool["inputSchema"]["properties"]["requirement"]["oneOf"][0];
        assert_eq!(dim["additionalProperties"], false);
        assert_eq!(
            dim["properties"]["measure"]["enum"],
            json!(["diameter", "length"])
        );
        assert_eq!(
            dim["properties"]["nominal"]["properties"]["unit"]["enum"],
            json!(["um", "mm", "cm", "m", "in", "ft"])
        );
    }

    #[test]
    fn customer_guidance_rewrites_summary_and_findings_too() {
        let mut res = ToolResult::refusal("Run inspect_geometry first.", "Use check_dfm next.");
        res.findings
            .push("Missing inspect_geometry evidence.".into());
        rewrite_guidance(&mut res, Role::Customer);
        assert_eq!(res.summary, "Run geometry.inspect first.");
        assert_eq!(res.findings, ["Missing geometry.inspect evidence."]);
        assert_eq!(res.recovery_hint.as_deref(), Some("Use dfm.check next."));
    }

    #[test]
    fn staff_damaged_log_during_approver_check_returns_internal_error() {
        let dir = tempfile::tempdir().unwrap();
        let tenant = harness_core::TenantId::parse("acme").unwrap();
        let actor = harness_core::ActorId::parse("alice").unwrap();
        let tenant_dir = dir.path().join("acme");
        std::fs::create_dir_all(&tenant_dir).unwrap();
        std::fs::write(tenant_dir.join("events.head"), b"not-json").unwrap();
        let hub = Hub::open(dir.path());
        let identity = Identity::staff(tenant, actor);
        let outcome = call(&hub, &identity, "capabilities.get", &json!({}));
        assert!(
            matches!(outcome, Err(CallError::Internal(_))),
            "expected CallError::Internal for damaged log, got {outcome:?}"
        );
    }
}
