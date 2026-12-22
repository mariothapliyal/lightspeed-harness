//! `lsh commands`: every `lsh` command and flag, every hub command name and
//! every gateway tool, read from the code itself.
//!
//! The answer is checked in as `schema/commands.json`, and a test fails when
//! it is stale, so a renamed flag or tool shows in review. Clients that call
//! `lsh` (the Python agent and the Mac app) are checked against that file by
//! `scripts/check_clients.py`.

use clap::{ArgAction, Command};
use harness_core::hub::Command as HubCommand;
use harness_core::Role;
use serde_json::{json, Map, Value};

/// Raise when the shape of this answer changes.
pub const CATALOGUE_FORMAT: u32 = 1;

/// The catalogue of `cli`, the `lsh` command tree.
pub fn catalogue(cli: &Command) -> Value {
    json!({
        "format": CATALOGUE_FORMAT,
        "lsh": {
            "global_flags": cli
                .get_arguments()
                .filter(|arg| arg.is_global_set())
                .map(argument)
                .collect::<Vec<_>>(),
            "commands": cli
                .get_subcommands()
                .filter(|command| command.get_name() != "help")
                .map(command)
                .collect::<Vec<_>>(),
            "exit_codes": {
                "0": "success",
                "1": "the command was refused",
                "2": "bad arguments",
                "3": "an inspection or check ran and did not pass",
            },
        },
        "hub": {
            "commands": HubCommand::all_kinds().collect::<Vec<_>>(),
            "result": {
                "ok": "boolean",
                "summary": "text",
                "findings": "list of findings",
                "artifacts": "list of artifact digests",
                "next_actions": "list of suggested next commands",
                "recovery_hint": "text or null: how to recover from a refusal",
                "metadata": "object: the command's own answer",
            },
        },
        "gateway": {
            "tools": gateway_tools(),
        },
    })
}

fn command(command: &Command) -> Value {
    let mut entry = Map::new();
    entry.insert("name".into(), json!(command.get_name()));
    if let Some(about) = command.get_about() {
        entry.insert("about".into(), json!(about.to_string()));
    }
    let arguments: Vec<Value> = command
        .get_arguments()
        .filter(|arg| !arg.is_global_set() && !is_builtin(arg))
        .map(argument)
        .collect();
    if !arguments.is_empty() {
        entry.insert("arguments".into(), json!(arguments));
    }
    let subcommands: Vec<Value> = command
        .get_subcommands()
        .filter(|sub| sub.get_name() != "help")
        .map(self::command)
        .collect();
    if !subcommands.is_empty() {
        entry.insert("commands".into(), json!(subcommands));
    }
    Value::Object(entry)
}

/// clap's own `--help` and `--version`. An argument of ours may be named
/// `version` too, so this goes by what the argument does, not its name.
fn is_builtin(arg: &clap::Arg) -> bool {
    matches!(
        arg.get_action(),
        ArgAction::Help | ArgAction::HelpShort | ArgAction::HelpLong | ArgAction::Version
    )
}

fn argument(arg: &clap::Arg) -> Value {
    let mut entry = Map::new();
    entry.insert("id".into(), json!(arg.get_id().as_str()));
    match arg.get_long() {
        Some(long) => {
            entry.insert("flag".into(), json!(format!("--{long}")));
        }
        None if arg.is_positional() => {
            entry.insert("positional".into(), json!(true));
        }
        None => {}
    }
    if let Some(short) = arg.get_short() {
        entry.insert("short".into(), json!(format!("-{short}")));
    }
    let takes_value = arg.get_action().takes_values();
    entry.insert("takes_value".into(), json!(takes_value));
    if arg.is_required_set() {
        entry.insert("required".into(), json!(true));
    }
    let repeats = matches!(arg.get_action(), ArgAction::Append | ArgAction::Count)
        || arg
            .get_num_args()
            .is_some_and(|range| range.max_values() > 1);
    if repeats {
        entry.insert("repeats".into(), json!(true));
    }
    if let Some(env) = arg.get_env() {
        entry.insert("env".into(), json!(env.to_string_lossy()));
    }
    let values: Vec<String> = arg
        .get_possible_values()
        .iter()
        .filter(|value| !value.is_hide_set())
        .map(|value| value.get_name().to_owned())
        .collect();
    if takes_value && !values.is_empty() {
        entry.insert("values".into(), json!(values));
    }
    if let Some(help) = arg.get_help() {
        entry.insert("help".into(), json!(help.to_string()));
    }
    Value::Object(entry)
}

/// Each gateway tool: its name, the hub command it runs, who may call it,
/// and its input schema.
fn gateway_tools() -> Vec<Value> {
    let staff = harness_gateway::tools_for(Role::Staff);
    let schemas: Map<String, Value> = staff
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|tool| {
            let name = tool.get("name")?.as_str()?.to_owned();
            Some((
                name,
                tool.get("inputSchema").cloned().unwrap_or(Value::Null),
            ))
        })
        .collect();
    harness_gateway::registered()
        .into_iter()
        .map(|(name, hub, staff_only)| {
            json!({
                "name": name,
                "hub_command": if hub.is_empty() { Value::Null } else { json!(hub) },
                "audience": if staff_only { "staff" } else { "customer and staff" },
                "input_schema": schemas.get(name).cloned().unwrap_or(Value::Null),
            })
        })
        .collect()
}
