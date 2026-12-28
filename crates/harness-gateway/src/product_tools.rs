//! Product development tools (docs/19-product-development.md and docs/23-design-tab.md).
//!
//! Each tool's name is the hub command it runs. Named-person design adoption
//! returns a refusal over the gateway, and `registry::call` refuses every call by a
//! staff identity that is a declared approver of its tenant at the time of
//! the call, so a staff network token cannot act as a named person. A
//! customer credential is not checked this way: it reaches only the customer
//! tools, including the tenant-local design reads, dry-run and proposal.
//! See "Step 11's gateway tools" in docs/19-product-development.md.

use std::collections::BTreeMap;

use harness_core::assembly::AssemblyCommand;
use harness_core::autonomy::AutonomyCommand;
use harness_core::build::{BuildCommand, Status};
use harness_core::design::{
    ApplyInput, DesignCommand, DesignRequestInput, FileBytes, PreflightInput, ProposalInput,
    ProposalSource, SourceInput, SubmitInput,
};
use harness_core::exchange::{self, Format};
use harness_core::gate::{ChangeRequest, GateCommand, GateTarget, Level};
use harness_core::lots::UnitCommand;
use harness_core::product::{Item, ProductCommand, Target};
use harness_core::sourcing::SourcingCommand;
use harness_core::study::{Reported, StudyCommand};
use harness_core::verification::VerificationCommand;
use harness_core::{
    BuildId, CatalogueId, Command, Digest, LotId, PartId, ProductId, SerialId, StudyId,
};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};

use crate::registry::{decode, invalid, schema, Args, ArgsResult, Audience, Tool, ToolAction};

/// The levels a gateway caller may ask the hub to pass. The hub still decides.
pub(crate) const GATEWAY_LEVELS: [Level; 2] = [Level::Concept, Level::Prototype];

/// Line statuses a gateway caller may set. `received` and `made` say that items
/// are in hand, which only a named person may say.
const GATEWAY_STATUSES: [Status; 4] = [
    Status::ToGet,
    Status::Ordered,
    Status::ToMake,
    Status::InWork,
];

fn parse<T: DeserializeOwned>(a: &Args<'_>, key: &str) -> ArgsResult<T> {
    serde_json::from_value(a.value(key)?.clone())
        .map_err(|error| invalid(format!("Argument {key:?}: {error}")))
}

fn maybe<T: DeserializeOwned>(a: &Args<'_>, key: &str) -> ArgsResult<Option<T>> {
    a.0.get(key)
        .map(|value| {
            serde_json::from_value(value.clone())
                .map_err(|error| invalid(format!("Argument {key:?}: {error}")))
        })
        .transpose()
}

fn id<T>(a: &Args<'_>, key: &str, read: fn(&str) -> harness_core::Result<T>) -> ArgsResult<T> {
    read(a.text(key)?).map_err(invalid)
}

fn maybe_digest(a: &Args<'_>, key: &str) -> ArgsResult<Option<Digest>> {
    a.maybe_text(key)?
        .map(Digest::parse)
        .transpose()
        .map_err(invalid)
}

fn change(a: &Args<'_>) -> ArgsResult<Option<ChangeRequest>> {
    maybe(a, "change")
}

fn flag(a: &Args<'_>, key: &str) -> ArgsResult<bool> {
    Ok(maybe::<bool>(a, key)?.unwrap_or(false))
}

fn count_arg(a: &Args<'_>, key: &str) -> ArgsResult<u32> {
    a.value(key)?
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .filter(|&n| n > 0)
        .ok_or_else(|| {
            invalid(format!(
                "Argument {key:?} must be an integer from 1 to 4294967295"
            ))
        })
}

/// The one argument of `keys` that is given, with its text.
fn exactly_one<'a>(a: &Args<'a>, keys: &[&'static str]) -> ArgsResult<(&'static str, &'a str)> {
    let mut given = keys.iter().filter(|key| a.0.contains_key(**key));
    match (given.next(), given.next()) {
        (Some(key), None) => Ok((key, a.text(key)?)),
        _ => Err(invalid(format!("Give exactly one of {}", keys.join(", ")))),
    }
}

/// Files by name, each as standard padded base64.
fn files(a: &Args<'_>, key: &str) -> ArgsResult<BTreeMap<String, Vec<u8>>> {
    let object = a.value(key)?.as_object().ok_or_else(|| {
        invalid(format!(
            "Argument {key:?} must be an object of base64 files"
        ))
    })?;
    object
        .iter()
        .map(|(name, value)| {
            let text = value.as_str().ok_or_else(|| {
                invalid(format!(
                    "Argument {key:?}: {name:?} must be a base64 string"
                ))
            })?;
            Ok((name.clone(), decode(key, text)?))
        })
        .collect()
}

fn product(command: ProductCommand) -> ArgsResult<Command> {
    Ok(Command::Product(command))
}

fn sourcing(command: SourcingCommand) -> ArgsResult<Command> {
    product(ProductCommand::Sourcing(command))
}

fn build(command: BuildCommand) -> ArgsResult<Command> {
    product(ProductCommand::Build(command))
}

fn units(command: UnitCommand) -> ArgsResult<Command> {
    build(BuildCommand::Units(command))
}

fn verify(command: VerificationCommand) -> ArgsResult<Command> {
    product(ProductCommand::Verify(command))
}

fn design(command: DesignCommand) -> ArgsResult<Command> {
    product(ProductCommand::Design(command))
}

fn assembly(command: AssemblyCommand) -> ArgsResult<Command> {
    product(ProductCommand::Assembly(command))
}

fn study(command: StudyCommand) -> ArgsResult<Command> {
    product(ProductCommand::Study(command))
}

fn gate(command: GateCommand) -> ArgsResult<Command> {
    product(ProductCommand::Gate(command))
}

fn submit(a: &Args<'_>) -> ArgsResult<Command> {
    let source = match (
        a.0.contains_key("script_files"),
        a.0.contains_key("exact_outputs"),
    ) {
        (true, false) => SourceInput::Script {
            files: files(a, "script_files")?
                .into_iter()
                .map(|(path, bytes)| (path, FileBytes(bytes)))
                .collect(),
            entry: a
                .maybe_text("entry")?
                .ok_or_else(|| invalid("Script source needs an \"entry\" file"))?
                .to_owned(),
        },
        (false, true) => {
            if a.0.contains_key("entry") {
                return Err(invalid("\"entry\" is for script source only"));
            }
            SourceInput::Exact {
                outputs: files(a, "exact_outputs")?
                    .into_iter()
                    .map(|(name, bytes)| (name, FileBytes(bytes)))
                    .collect(),
            }
        }
        _ => {
            return Err(invalid(
                "Give exactly one of script_files (with entry) or exact_outputs",
            ))
        }
    };
    let outputs = parse::<BTreeMap<String, String>>(a, "outputs")?
        .into_iter()
        .map(|(name, part)| Ok((name, PartId::parse(&part).map_err(invalid)?)))
        .collect::<ArgsResult<_>>()?;
    let claimed = match a.0.contains_key("claimed") {
        true => files(a, "claimed")?
            .into_iter()
            .map(|(name, bytes)| (name, Digest::of(&bytes)))
            .collect(),
        false => BTreeMap::new(),
    };
    design(DesignCommand::Submit(Box::new(SubmitInput {
        source,
        parameters: maybe(a, "parameters")?.unwrap_or_default(),
        outputs,
        base_revisions: parse(a, "base_revisions")?,
        materials: maybe(a, "materials")?.unwrap_or_default(),
        predictions: maybe(a, "predictions")?.unwrap_or_default(),
        claimed,
    })))
}

fn preflight_source(source: &Value) -> ArgsResult<(BTreeMap<String, FileBytes>, String)> {
    match source {
        Value::String(text) => {
            let mut map = BTreeMap::new();
            map.insert("design.json".to_owned(), FileBytes(text.as_bytes().to_vec()));
            Ok((map, "design.json".to_owned()))
        }
        Value::Object(obj) => {
            if let Some(script_files_val) = obj.get("script_files") {
                let files_obj = script_files_val.as_object().ok_or_else(|| {
                    invalid("Argument \"source.script_files\" must be an object of base64 files")
                })?;
                let mut map = BTreeMap::new();
                for (name, val) in files_obj {
                    let text = val.as_str().ok_or_else(|| {
                        invalid(format!(
                            "Argument \"source.script_files\": {name:?} must be a base64 string"
                        ))
                    })?;
                    map.insert(name.clone(), FileBytes(decode("source.script_files", text)?));
                }
                let entry = obj
                    .get("entry")
                    .and_then(Value::as_str)
                    .ok_or_else(|| invalid("Argument \"source.entry\" is required with script_files"))?
                    .to_owned();
                return Ok((map, entry));
            }
            if let Some(files_val) = obj.get("files") {
                let files_obj = files_val.as_object().ok_or_else(|| {
                    invalid("Argument \"source.files\" must be an object mapping file paths to contents")
                })?;
                let base64_encoded = obj
                    .get("encoding")
                    .and_then(Value::as_str)
                    .is_some_and(|enc| enc.eq_ignore_ascii_case("base64"));
                let mut map = BTreeMap::new();
                for (name, val) in files_obj {
                    let bytes = match val {
                        Value::String(text) if base64_encoded => decode("source.files", text)?,
                        Value::String(text) => text.as_bytes().to_vec(),
                        Value::Object(_) | Value::Array(_) => serde_json::to_vec(val)
                            .map_err(|error| invalid(format!("Argument \"source.files\": {name:?}: {error}")))?,
                        _ => {
                            return Err(invalid(format!(
                                "Argument \"source.files\": {name:?} must be a string or JSON object"
                            )));
                        }
                    };
                    map.insert(name.clone(), FileBytes(bytes));
                }
                let entry = match obj.get("entry") {
                    Some(val) => val
                        .as_str()
                        .ok_or_else(|| invalid("Argument \"source.entry\" must be a string"))?
                        .to_owned(),
                    None if map.contains_key("design.json") => "design.json".to_owned(),
                    None if map.len() == 1 => map.keys().next().cloned().unwrap_or_default(),
                    None => {
                        return Err(invalid(
                            "Argument \"source.entry\" is required when source.files has multiple files",
                        ));
                    }
                };
                return Ok((map, entry));
            }
            // Otherwise treat the object directly as a SolidCraft design JSON document.
            let bytes = serde_json::to_vec(source)
                .map_err(|error| invalid(format!("Argument \"source\": {error}")))?;
            let mut map = BTreeMap::new();
            map.insert("design.json".to_owned(), FileBytes(bytes));
            Ok((map, "design.json".to_owned()))
        }
        _ => Err(invalid(
            "Argument \"source\" must be a SolidCraft design JSON object, UTF-8 string, or {files, entry} bundle",
        )),
    }
}

fn preflight(a: &Args<'_>) -> ArgsResult<Command> {
    let (files, entry) = preflight_source(a.value("source")?)?;
    let quantity = match a.0.get("quantity") {
        Some(val) => Some(
            val.as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .ok_or_else(|| {
                    invalid("Argument \"quantity\" must be an integer from 1 to 4294967295")
                })?,
        ),
        None => None,
    };
    design(DesignCommand::Preflight(Box::new(PreflightInput {
        files,
        entry,
        base: a.digest("base")?,
        parameters: maybe(a, "parameters")?.unwrap_or_default(),
        output: a.maybe_text("output")?.map(str::to_owned),
        material: a.maybe_text("material")?.map(str::to_owned),
        quantity,
        predictions: maybe(a, "predictions")?.unwrap_or_default(),
    })))
}

fn where_used(a: &Args<'_>) -> ArgsResult<Command> {
    let digest = |text: &str| Digest::parse(text).map_err(invalid);
    let target = match exactly_one(
        a,
        &[
            "part",
            "product",
            "part_revision",
            "product_revision",
            "artifact",
        ],
    )? {
        ("part", text) => Target::Part(PartId::parse(text).map_err(invalid)?),
        ("product", text) => Target::Product(ProductId::parse(text).map_err(invalid)?),
        ("part_revision", text) => Target::Item(Item::PartRevision(digest(text)?)),
        ("product_revision", text) => Target::Item(Item::ProductRevision(digest(text)?)),
        (_, text) => Target::Item(Item::External(digest(text)?)),
    };
    product(ProductCommand::WhereUsed { target })
}

fn list_offers(a: &Args<'_>) -> ArgsResult<Command> {
    let item = match exactly_one(a, &["catalogue", "part_revision", "artifact"])? {
        ("catalogue", text) => Item::Catalogue(CatalogueId::parse(text).map_err(invalid)?),
        ("part_revision", text) => Item::PartRevision(Digest::parse(text).map_err(invalid)?),
        (_, text) => Item::External(Digest::parse(text).map_err(invalid)?),
    };
    sourcing(SourcingCommand::ListOffers { item })
}

fn set_status(a: &Args<'_>) -> ArgsResult<Command> {
    let status: Status = parse(a, "status")?;
    if status.is_done() {
        return Err(invalid(
            "Only a person named in the sourcing policy may mark a line received or made",
        ));
    }
    build(BuildCommand::SetStatus {
        build: id(a, "build", BuildId::parse)?,
        line: parse(a, "line")?,
        status,
        source: maybe(a, "source")?,
    })
}

fn pass(a: &Args<'_>) -> ArgsResult<Command> {
    let level: Level = parse(a, "level")?;
    if !GATEWAY_LEVELS.contains(&level) {
        return Err(invalid(
            "Over the gateway a gate may be passed at concept or prototype only",
        ));
    }
    gate(GateCommand::Pass {
        revision: a.digest("revision")?,
        level,
    })
}

fn import(a: &Args<'_>) -> ArgsResult<Command> {
    let format: Format = parse(a, "format")?;
    let text = String::from_utf8(a.bytes("document_base64")?)
        .map_err(|_| invalid("Argument \"document_base64\" must hold UTF-8 text"))?;
    product(ProductCommand::Import {
        product: id(a, "product", ProductId::parse)?,
        doc: exchange::parse(format, &text).map_err(invalid)?,
        change: change(a)?,
    })
}

pub(crate) fn tools() -> Vec<Tool> {
    let staff = |name, description, fields: &[(&str, Value, bool)], command| Tool {
        name,
        hub_name: name,
        description,
        audience: Audience::Staff,
        schema: schema(fields),
        action: ToolAction::Command(command),
    };
    let customer = |name, description, fields: &[(&str, Value, bool)], command| Tool {
        audience: Audience::Everyone,
        ..staff(name, description, fields, command)
    };
    use crate::registry::field::{count, digest, name, rev, text};
    let base64 = || json!({"type": "string", "contentEncoding": "base64"});
    let files_schema = || json!({"type": "object", "additionalProperties": base64()});
    let object = |description: &str| json!({"type": "object", "description": description});
    let list = |description: &str| json!({"type": "array", "description": description});
    let quantity = || json!({"type": ["string", "number"], "description": "A decimal quantity in the line's unit"});
    let change_schema = || {
        json!({
            "type": "object",
            "description": "Why the revision is made; required once the product is baselined",
            "properties": {
                "reason": {"type": "string"},
                "closes": {"type": "array", "items": {"type": "string"}},
            },
            "required": ["reason"],
            "additionalProperties": false,
        })
    };
    let item = || {
        json!({"oneOf": [
            {"type": "object", "properties": {"catalogue": name()}, "required": ["catalogue"], "additionalProperties": false},
            {"type": "object", "properties": {"part_revision": digest()}, "required": ["part_revision"], "additionalProperties": false},
            {"type": "object", "properties": {"product_revision": digest()}, "required": ["product_revision"], "additionalProperties": false},
            {"type": "object", "properties": {"external": digest()}, "required": ["external"], "additionalProperties": false},
        ]})
    };
    let line = || {
        json!({
            "type": "object",
            "description": "A build line, named by its item; unit and route only when the item is on more than one line",
            "properties": {
                "item": item(),
                "unit": {"enum": ["each", "mm", "g", "ml"]},
                "route": {"enum": ["make", "buy", "buy_custom"]},
            },
            "required": ["item"],
            "additionalProperties": false,
        })
    };
    let all_levels = || json!({"enum": Level::ALL});
    let format = || json!({"enum": ["csv", "markdown", "bom_toml"]});
    vec![
        // Products
        staff(
            "product.create",
            "Create a product.",
            &[("product", name(), true), ("name", text(), true)],
            |a, _| {
                product(ProductCommand::Create {
                    product: id(a, "product", ProductId::parse)?,
                    name: a.text("name")?.to_owned(),
                })
            },
        ),
        staff(
            "product.revise",
            "Record a product revision from a full list of lines.",
            &[
                ("product", name(), true),
                ("parent", digest(), false),
                (
                    "lines",
                    list("Lines, each with designator, item, quantity and route"),
                    true,
                ),
                ("change", change_schema(), false),
            ],
            |a, _| {
                product(ProductCommand::Revise {
                    product: id(a, "product", ProductId::parse)?,
                    parent: maybe_digest(a, "parent")?,
                    lines: parse(a, "lines")?,
                    change: change(a)?,
                })
            },
        ),
        staff(
            "product.update",
            "Record a product revision whose lines name the latest revision of each part and sub-assembly.",
            &[("product", name(), true), ("change", change_schema(), false)],
            |a, _| {
                product(ProductCommand::Update {
                    product: id(a, "product", ProductId::parse)?,
                    change: change(a)?,
                })
            },
        ),
        staff(
            "product.bom",
            "Read the engineering bill of materials of a product revision.",
            &[("revision", digest(), true), ("flat", json!({"type": "boolean"}), false)],
            |a, _| {
                product(ProductCommand::Bom {
                    revision: a.digest("revision")?,
                    flatten: flag(a, "flat")?,
                })
            },
        ),
        staff(
            "product.where_used",
            "Find every product revision that uses an item. Give exactly one argument.",
            &[
                ("part", name(), false),
                ("product", name(), false),
                ("part_revision", digest(), false),
                ("product_revision", digest(), false),
                ("artifact", digest(), false),
            ],
            |a, _| where_used(a),
        ),
        staff(
            "product.import",
            "Add the rows of a parts list (bom_toml, csv or markdown) to a product.",
            &[
                ("product", name(), true),
                ("format", format(), true),
                ("document_base64", base64(), true),
                ("change", change_schema(), false),
            ],
            |a, _| import(a),
        ),
        staff(
            "product.export",
            "Write a product revision's bill of materials, or its cost at one build quantity, as text.",
            &[
                ("revision", digest(), true),
                ("format", format(), true),
                ("cost_quantity", count(), false),
            ],
            |a, _| {
                product(ProductCommand::Export {
                    revision: a.digest("revision")?,
                    format: parse(a, "format")?,
                    cost_at: a
                        .0
                        .contains_key("cost_quantity")
                        .then(|| count_arg(a, "cost_quantity"))
                        .transpose()?,
                })
            },
        ),
        staff(
            "product.impact",
            "Show what a change from one product revision to another makes stale.",
            &[("from", digest(), true), ("to", digest(), true)],
            |a, _| {
                product(ProductCommand::Impact {
                    from: a.digest("from")?,
                    to: a.digest("to")?,
                })
            },
        ),
        staff(
            "cost.estimate",
            "Record a provisional cost for an item, with its reasoning.",
            &[("estimate", object("The estimate, as lsh product estimate reads it"), true)],
            |a, _| {
                sourcing(SourcingCommand::RecordEstimate {
                    content: parse(a, "estimate")?,
                })
            },
        ),
        staff(
            "cost.roll_up",
            "Cost a product revision in NZD, ex GST first, at each build quantity.",
            &[
                ("revision", digest(), true),
                (
                    "quantities",
                    json!({"type": "array", "items": count(), "minItems": 1}),
                    true,
                ),
            ],
            |a, _| {
                sourcing(SourcingCommand::RollUp {
                    revision: a.digest("revision")?,
                    quantities: parse(a, "quantities")?,
                })
            },
        ),
        // Catalogue and offers
        staff(
            "catalogue.add",
            "Add a catalogue item: name, class, attributes and an optional standard.",
            &[
                ("item", name(), true),
                ("content", object("The catalogue item"), true),
            ],
            |a, _| {
                sourcing(SourcingCommand::AddCatalogueItem {
                    item: id(a, "item", CatalogueId::parse)?,
                    content: parse(a, "content")?,
                })
            },
        ),
        staff(
            "offer.record",
            "Record a supplier's listing with a saved copy of it, sent as base64.",
            &[
                ("offer", object("The offer, as lsh offer record reads it"), true),
                ("capture_base64", base64(), true),
                ("media_type", text(), true),
            ],
            |a, _| {
                sourcing(SourcingCommand::RecordOffer {
                    spec: parse(a, "offer")?,
                    capture: a.bytes("capture_base64")?,
                    capture_media_type: a.text("media_type")?.to_owned(),
                })
            },
        ),
        staff(
            "offer.show",
            "Show one offer with its attribute comparison and standing.",
            &[("offer", digest(), true)],
            |a, _| {
                sourcing(SourcingCommand::ShowOffer {
                    offer: a.digest("offer")?,
                })
            },
        ),
        staff(
            "offer.list",
            "List the offers for an item. Give exactly one argument.",
            &[
                ("catalogue", name(), false),
                ("part_revision", digest(), false),
                ("artifact", digest(), false),
            ],
            |a, _| list_offers(a),
        ),
        // Builds
        staff(
            "build.start",
            "Start a build of a product revision.",
            &[
                ("build", name(), true),
                ("revision", digest(), true),
                ("quantity", count(), true),
            ],
            |a, _| {
                build(BuildCommand::Start {
                    build: id(a, "build", BuildId::parse)?,
                    revision: a.digest("revision")?,
                    quantity: count_arg(a, "quantity")?,
                })
            },
        ),
        staff(
            "build.set_status",
            "Set a line's status. received and made are for a named person and are refused here.",
            &[
                ("build", name(), true),
                ("line", line(), true),
                ("status", json!({"enum": GATEWAY_STATUSES}), true),
                (
                    "source",
                    object("Where the items come from: an offer, a run or stock"),
                    false,
                ),
            ],
            |a, _| set_status(a),
        ),
        staff(
            "build.substitute",
            "Record that a different item was used on a line, with the reason.",
            &[
                ("build", name(), true),
                ("line", line(), true),
                ("with", item(), true),
                ("reason", text(), true),
            ],
            |a, _| {
                build(BuildCommand::Substitute {
                    build: id(a, "build", BuildId::parse)?,
                    line: parse(a, "line")?,
                    with: parse::<Item>(a, "with")?,
                    reason: a.text("reason")?.to_owned(),
                })
            },
        ),
        staff(
            "build.as_built",
            "Show what went into a build and how it differs from the design.",
            &[("build", name(), true)],
            |a, _| {
                build(BuildCommand::AsBuilt {
                    build: id(a, "build", BuildId::parse)?,
                })
            },
        ),
        staff(
            "build.draft_procedure",
            "Draft an assembly procedure for the run ledger from a product revision.",
            &rev(),
            |a, _| {
                build(BuildCommand::DraftProcedure {
                    revision: a.digest("revision")?,
                })
            },
        ),
        staff(
            "build.assign_serials",
            "Give each unit of a build its serial number.",
            &[
                ("build", name(), true),
                ("serials", json!({"type": "array", "items": name()}), true),
            ],
            |a, _| {
                units(UnitCommand::AssignSerials {
                    build: id(a, "build", BuildId::parse)?,
                    serials: parse::<Vec<String>>(a, "serials")?
                        .iter()
                        .map(|serial| SerialId::parse(serial).map_err(invalid))
                        .collect::<ArgsResult<_>>()?,
                })
            },
        ),
        staff(
            "build.install",
            "Record that a unit holds some of a lot.",
            &[
                ("build", name(), true),
                ("line", line(), true),
                ("serial", name(), true),
                ("lot", name(), true),
                ("quantity", quantity(), true),
            ],
            |a, _| {
                units(UnitCommand::Install {
                    build: id(a, "build", BuildId::parse)?,
                    line: parse(a, "line")?,
                    unit: id(a, "serial", SerialId::parse)?,
                    lot: id(a, "lot", LotId::parse)?,
                    quantity: parse(a, "quantity")?,
                })
            },
        ),
        staff(
            "build.where_lot",
            "Find every delivery of a lot and every unit that holds it.",
            &[("lot", name(), true)],
            |a, _| {
                units(UnitCommand::WhereLot {
                    lot: id(a, "lot", LotId::parse)?,
                })
            },
        ),
        staff(
            "build.plan_assembly",
            "Propose the order of assembly: steps, each with title, tool and items. A named person confirms it.",
            &[
                ("revision", digest(), true),
                ("steps", list("Steps, each with title, tool and items"), true),
            ],
            |a, _| {
                units(UnitCommand::PlanAssembly {
                    revision: a.digest("revision")?,
                    steps: parse(a, "steps")?,
                })
            },
        ),
        // Requirements and assumptions
        staff(
            "product.requirement.add",
            "Propose a product requirement: product, statement, source, and optionally method and check. A named person confirms it.",
            &[("requirement", object("The requirement"), true)],
            |a, _| {
                verify(VerificationCommand::AddRequirement {
                    content: parse(a, "requirement")?,
                })
            },
        ),
        staff(
            "verification.check",
            "Run every hub check of the product's confirmed requirements on a product revision.",
            &rev(),
            |a, _| {
                verify(VerificationCommand::RunChecks {
                    revision: a.digest("revision")?,
                })
            },
        ),
        staff(
            "verification.record",
            "Record an inspection, test or outside analysis. A demonstration needs a named witness.",
            &[("result", object("The result, as lsh requirement record reads it"), true)],
            |a, _| {
                verify(VerificationCommand::RecordResult {
                    content: parse(a, "result")?,
                })
            },
        ),
        staff(
            "verification.matrix",
            "Show each requirement's state for a product revision.",
            &rev(),
            |a, _| {
                verify(VerificationCommand::Matrix {
                    revision: a.digest("revision")?,
                })
            },
        ),
        staff(
            "verification.record_structural",
            "Have the hub read a stored FieldCraft report about a part of a product revision.",
            &[
                ("product_revision", digest(), true),
                ("report", digest(), true),
            ],
            |a, _| {
                verify(VerificationCommand::RecordStructural {
                    product_revision: a.digest("product_revision")?,
                    report: a.digest("report")?,
                })
            },
        ),
        staff(
            "assumption.record",
            "Record an assumption: product, question and assumed answer. A named person answers it.",
            &[
                ("assumption", object("The assumption"), true),
                ("revisions", json!({"type": "array", "items": digest()}), false),
            ],
            |a, _| {
                verify(VerificationCommand::RecordAssumption {
                    content: parse(a, "assumption")?,
                    revisions: maybe(a, "revisions")?.unwrap_or_default(),
                })
            },
        ),
        staff(
            "assumption.rest_on",
            "Record that a product revision rests on an assumption.",
            &[("assumption", digest(), true), ("revision", digest(), true)],
            |a, _| {
                verify(VerificationCommand::RestOn {
                    assumption: a.digest("assumption")?,
                    revision: a.digest("revision")?,
                })
            },
        ),
        staff(
            "assumption.list",
            "List a product's assumptions: the questions waiting for a person.",
            &[
                ("product", name(), true),
                ("open_only", json!({"type": "boolean"}), false),
            ],
            |a, _| {
                verify(VerificationCommand::ListAssumptions {
                    product: id(a, "product", ProductId::parse)?,
                    open_only: flag(a, "open_only")?,
                })
            },
        ),
        // Design and assembly
        staff(
            "design.apply",
            "Rebuild a SolidCraft design and make its body the current revision of a part, creating the part if needed. No proposal or adoption is required.",
            &[
                ("source", json!({
                    "description": "SolidCraft design JSON object, UTF-8 JSON string, or a design.preflight source bundle.",
                    "anyOf": [{"type": "object"}, {"type": "string"}]
                }), true),
                ("part", name(), false),
                ("name", text(), false),
                ("base", json!({"type": "string", "pattern": "^[0-9a-f]{64}$",
                    "description": "Expected current revision. Omit to use the current head, or to create the first revision of a part."}), false),
                ("output", name(), false),
                ("parameters", object("Parameters by name: value, unit, min, max"), false),
                ("materials", json!({"type": "object", "additionalProperties": text()}), false),
                ("predictions", object("Predictions by output: volume_mm3, bbox_mm"), false),
            ],
            |a, _| {
                let (files, entry) = preflight_source(a.value("source")?)?;
                design(DesignCommand::Apply(Box::new(ApplyInput {
                    files,
                    entry,
                    part: maybe(a, "part")?,
                    name: a.maybe_text("name")?.map(str::to_owned),
                    base: maybe_digest(a, "base")?,
                    output: a.maybe_text("output")?.map(str::to_owned),
                    parameters: maybe(a, "parameters")?.unwrap_or_default(),
                    materials: maybe(a, "materials")?.unwrap_or_default(),
                    predictions: maybe(a, "predictions")?.unwrap_or_default(),
                })))
            },
        ),
        staff(
            "design.submit",
            "Submit a design for the hub to rebuild and check: script_files with entry, or exact_outputs, as base64.",
            &[
                ("outputs", json!({"type": "object", "additionalProperties": name()}), true),
                ("base_revisions", json!({
                    "type": "object",
                    "description": "Expected current part revision for every output name; null only when the part has no revisions.",
                    "additionalProperties": {"anyOf": [digest(), {"type": "null"}]}
                }), true),
                ("script_files", files_schema(), false),
                ("entry", text(), false),
                ("exact_outputs", files_schema(), false),
                ("parameters", object("Parameters by name: value, unit, min, max"), false),
                ("materials", json!({"type": "object", "additionalProperties": text()}), false),
                ("predictions", object("Predictions by output: volume_mm3, bbox_mm"), false),
                ("claimed", files_schema(), false),
            ],
            |a, _| submit(a),
        ),
        staff(
            "design.rebuild",
            "Rebuild a submission again and check that the same files come out.",
            &[("submission", digest(), true)],
            |a, _| {
                design(DesignCommand::Rebuild {
                    submission: a.digest("submission")?,
                })
            },
        ),
        staff(
            "design.show",
            "Show a submission with its outputs, measurements and rebuild checks.",
            &[("submission", digest(), true)],
            |a, _| {
                design(DesignCommand::Show {
                    submission: a.digest("submission")?,
                })
            },
        ),
        customer(
            "design.context",
            "Read a part's design context: current revision, SolidCraft design JSON (when present), body names, measurements, DFM findings, open questions, current quote, simulated FieldCraft results, and outstanding requests.",
            &[
                ("part", name(), true),
                ("revision", digest(), false),
            ],
            |a, _| {
                design(DesignCommand::Context {
                    part: id(a, "part", PartId::parse)?,
                    revision: maybe_digest(a, "revision")?,
                })
            },
        ),
        customer(
            "design.preflight",
            "Dry-run a SolidCraft edit in memory against a base revision: validates base (refusing stale edits), rebuilds via the design worker, inspects geometry, runs DFM, and estimates price without writing a revision to the event log.",
            &[
                (
                    "source",
                    json!({
                        "description": "SolidCraft design JSON object, UTF-8 JSON string, or source bundle ({files, entry} or {script_files, entry} with base64).",
                        "anyOf": [
                            {"type": "object"},
                            {"type": "string"}
                        ]
                    }),
                    true,
                ),
                ("base", digest(), true),
                ("parameters", object("Parameters by name: value, unit, min, max"), false),
                ("output", name(), false),
                ("material", text(), false),
                ("quantity", json!({"type": "integer", "minimum": 1}), false),
                ("predictions", object("Predictions by output: volume_mm3, bbox_mm"), false),
            ],
            |a, _| preflight(a),
        ),
        customer(
            "design.propose",
            "Rebuild and check an edit against the current part revision and record a non-current proposal for a named person to review.",
            &[
                ("part", name(), true),
                ("source", json!({
                    "description": "SolidCraft design JSON object, UTF-8 JSON string, or a design.preflight source bundle.",
                    "anyOf": [{"type": "object"}, {"type": "string"}]
                }), true),
                ("base", digest(), true),
                ("rationale", text(), true),
                ("predictions", object("Predictions by output: volume_mm3, bbox_mm"), false),
                ("request_id", digest(), false),
            ],
            |a, _| {
                let (files, entry) = preflight_source(a.value("source")?)?;
                design(DesignCommand::Propose(Box::new(ProposalInput {
                    part: id(a, "part", PartId::parse)?,
                    source: ProposalSource { files, entry },
                    base: a.digest("base")?,
                    rationale: a.text("rationale")?.to_owned(),
                    predictions: maybe(a, "predictions")?.unwrap_or_default(),
                    request_id: maybe_digest(a, "request_id")?,
                })))
            },
        ),
        staff(
            "design.decline",
            "Close a proposal with an optional reason without changing the current revision.",
            &[("proposal", digest(), true), ("reason", text(), false)],
            |a, _| design(DesignCommand::Decline {
                proposal: a.digest("proposal")?,
                reason: a.maybe_text("reason")?.map(str::to_owned),
            }),
        ),
        staff(
            "design.request",
            "File a plain-text design goal pinned to a saved part revision, with an optional SolidCraft target.",
            &[
                ("part", name(), true),
                ("revision", digest(), true),
                ("goal", text(), true),
                ("target", json!({
                    "type": "object",
                    "required": ["kind"],
                    "additionalProperties": false,
                    "properties": {
                        "kind": {"type": "string", "enum": ["face", "edge", "body", "point"]},
                        "entity_id": {"type": "string"},
                        "label": {"type": "string"},
                        "point_mm": {"type": "array", "items": {"type": "number"}, "minItems": 3, "maxItems": 3},
                        "normal": {"type": "array", "items": {"type": "number"}, "minItems": 3, "maxItems": 3}
                    }
                }), false),
            ],
            |a, _| design(DesignCommand::Request(Box::new(DesignRequestInput {
                part: id(a, "part", PartId::parse)?,
                revision: a.digest("revision")?,
                goal: a.text("goal")?.to_owned(),
                target: maybe(a, "target")?,
            }))),
        ),
        staff(
            "design.requests",
            "List tenant design requests, optionally filtered by part and status.",
            &[
                ("part", name(), false),
                ("status", json!({"type": "string", "enum": ["open", "resolved", "dismissed"]}), false),
            ],
            |a, _| design(DesignCommand::Requests {
                part: a.maybe_text("part")?.map(PartId::parse).transpose().map_err(invalid)?,
                status: maybe(a, "status")?,
            }),
        ),
        staff(
            "design.resolve_request",
            "Resolve or dismiss an open design request. An optional proposal must match its part and base and have already been adopted or declined, respectively.",
            &[
                ("request_id", digest(), true),
                ("status", json!({"type": "string", "enum": ["resolved", "dismissed"]}), true),
                ("note", text(), false),
                ("proposal", digest(), false),
            ],
            |a, _| design(DesignCommand::ResolveRequest {
                request_id: a.digest("request_id")?,
                status: parse(a, "status")?,
                note: a.maybe_text("note")?.map(str::to_owned),
                proposal: maybe_digest(a, "proposal")?,
            }),
        ),
        customer(
            "design.changes",
            "Read tenant design changes from the beginning by default, or resume with next_cursor and the same part filter.",
            &[
                ("part", name(), false),
                ("after_seq", json!({"type": "integer", "const": 0, "description": "Optional explicit start at the beginning. Do not send with cursor."}), false),
                ("cursor", json!({"type": "string", "description": "Resume with the returned next_cursor and the same part filter. Do not send with after_seq."}), false),
            ],
            |a, _| {
                let cursor = a.maybe_text("cursor")?;
                match (a.0.get("after_seq"), cursor) {
                    (Some(_), Some(_)) => return Err(invalid("Do not send both after_seq and cursor.")),
                    (Some(seq), None) if seq.as_u64() == Some(0) => {}
                    (None, _) => {}
                    _ => return Err(invalid("Start with after_seq 0, or resume with next_cursor as cursor and the same part filter; do not send a numeric continuation.")),
                }
                design(DesignCommand::ChangesCursor {
                    part: a.maybe_text("part")?.map(PartId::parse).transpose().map_err(invalid)?,
                    cursor: cursor.map(str::to_owned),
                })
            },
        ),
        staff(
            "interface.define",
            "Define how two lines of a product meet.",
            &[("interface", object("The interface, as lsh assembly interface reads it"), true)],
            |a, _| {
                assembly(AssemblyCommand::DefineInterface {
                    content: parse(a, "interface")?,
                })
            },
        ),
        staff(
            "assembly.check",
            "Run the assembly checks on a product revision.",
            &rev(),
            |a, _| {
                assembly(AssemblyCommand::Check {
                    revision: a.digest("revision")?,
                })
            },
        ),
        staff(
            "assembly.show",
            "Show the latest assembly check of a product revision.",
            &rev(),
            |a, _| {
                assembly(AssemblyCommand::Show {
                    revision: a.digest("revision")?,
                })
            },
        ),
        staff(
            "assembly.import_step",
            "Make a product revision from a STEP assembly sent as base64: one line per distinct part.",
            &[
                ("product", name(), true),
                ("step_base64", base64(), true),
                ("change", change_schema(), false),
            ],
            |a, _| {
                assembly(AssemblyCommand::ImportStep {
                    product: id(a, "product", ProductId::parse)?,
                    step: FileBytes(a.bytes("step_base64")?),
                    change: change(a)?,
                })
            },
        ),
        // Studies
        staff(
            "study.open",
            "Open a study: product, question, fixed requirements, measures and budget.",
            &[("study", name(), true), ("content", object("The study"), true)],
            |a, _| {
                study(StudyCommand::Open {
                    study: id(a, "study", StudyId::parse)?,
                    content: parse(a, "content")?,
                })
            },
        ),
        staff(
            "study.add_candidate",
            "Add a product revision as a candidate. The hub checks and measures it.",
            &[
                ("study", name(), true),
                ("revision", digest(), true),
                ("note", text(), false),
                ("worker_seconds", json!({"type": "integer", "minimum": 0}), false),
                ("model_cents", json!({"type": "integer", "minimum": 0}), false),
            ],
            |a, _| {
                study(StudyCommand::AddCandidate {
                    study: id(a, "study", StudyId::parse)?,
                    revision: a.digest("revision")?,
                    spend: Reported {
                        worker_seconds: maybe(a, "worker_seconds")?,
                        model_cents: maybe(a, "model_cents")?,
                    },
                    note: a.maybe_text("note")?.map(str::to_owned),
                })
            },
        ),
        staff(
            "study.conclude",
            "Close a study: the hub ranks the candidates and writes the review packet.",
            &[("study", name(), true)],
            |a, _| {
                study(StudyCommand::Conclude {
                    study: id(a, "study", StudyId::parse)?,
                })
            },
        ),
        staff(
            "study.show",
            "Show a study: its candidates, the ranking so far and the budget used.",
            &[("study", name(), true)],
            |a, _| {
                study(StudyCommand::Show {
                    study: id(a, "study", StudyId::parse)?,
                })
            },
        ),
        // Gates
        staff(
            "gate.check",
            "List every condition of a gate for one exact revision: what is met and what is missing.",
            &[("revision", digest(), true), ("level", all_levels(), true)],
            |a, _| {
                gate(GateCommand::Check {
                    revision: a.digest("revision")?,
                    level: parse(a, "level")?,
                })
            },
        ),
        staff(
            "gate.show",
            "Show the levels a product's revisions hold. Give exactly one argument.",
            &[("product", name(), false), ("revision", digest(), false)],
            |a, _| {
                let target = match exactly_one(a, &["product", "revision"])? {
                    ("product", text) => {
                        GateTarget::Product(ProductId::parse(text).map_err(invalid)?)
                    }
                    (_, text) => GateTarget::Revision(Digest::parse(text).map_err(invalid)?),
                };
                gate(GateCommand::Show { target })
            },
        ),
        staff(
            "gate.pass",
            "Ask the hub to pass a gate at concept or prototype. The hub decides who may.",
            &[
                ("revision", digest(), true),
                ("level", json!({"enum": GATEWAY_LEVELS}), true),
            ],
            |a, _| pass(a),
        ),
        // Autonomy: reading only. Every other autonomy command is a named
        // person's decision, or the evidence such a decision rests on.
        staff(
            "autonomy.show",
            "Show each design class with its set and effective level and why they differ, the versions in force and the ceiling.",
            &[],
            |_, _| product(ProductCommand::Autonomy(AutonomyCommand::Show)),
        ),
    ]
}
