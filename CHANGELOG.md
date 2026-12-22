# Changelog

What changed for people and agents that use the harness. Each pull request adds a line under Unreleased; a release moves those lines under its version and date.

## Unreleased

### Machining

- The ISO post refuses a work offset that turns the part's axes, and a rotary axis away from zero; the independent reader refuses both too. Before, a turned offset was posted as a plain shift, so the program cut in the wrong place.
- More than one tool in a job needs tool length compensation, or the job is refused.
- Pocket stepover is capped at 0.85 of the smallest certain floor diameter.
- Programs retract to a declared machine-coordinate safe height (`G53 G00 Z`) before a tool change, a spindle stop and the end, and the reader checks it.
- Rapid moves are checked over the whole box they may sweep, with the declared rapid motion of the controller.
- The independent reader keeps its own axis model and move timing.

### Storage and speed

- Event logs roll over into segments of 16 MiB; the hash chain links segments.
- Digests are taken over the stored JSON, with a format version, so a log written by a newer `lsh` is refused rather than misread.
- Size and text limits are checked when a command arrives, not when an old log is replayed.
- The shop queue keeps a cache of each customer's orders, so a shop read does not replay every customer.
- Commands are planned on a copy of the state and committed under the lock only if nothing changed meanwhile; a plan that ran an outside worker is made again only under the lock.

### Server security

- A request whose body length is ambiguous is refused, and a body left unread closes the connection.
- One client address may hold at most 8 connections, and must send its headers within 5 seconds.
- Trial sign-ups are limited per client address, and each trial token's calls and storage are limited.
- On Linux, workers can run in a sandbox (`"sandbox": "linux"`); `lsh serve-http` refuses a worker with no sandbox unless given `--allow-unsandboxed-workers`. In it a worker has no socket of any kind, and cannot slow, pin or limit another process.
- A trial tenant's writes take turns, so uploads sent together no longer pass its storage limit many times over.

### Design

- Customer agents can read a design's context, dry-run an edit and propose it, through the gateway. A source rebuild there needs a sandboxed worker, and only a named person on the hub adopts a proposal.
- The Mac app's Design tab can hand a goal to an agent of your choice over MCP, scoped to one part, revision and request.

### Signed acts

- A named person can register a signing key (`lsh person register-key`). From then on every change in their name must be signed with it: `lsh --sign-key`, or `--signing-request` then `--signature` for a signer outside `lsh`. The log stores each signature and replay checks it again.
- Once any approver has a key, an approver without one is not treated as a named person until they register one.
- The Mac app can make a signing key in the Secure Enclave (Settings, General) and signs each change with Touch ID once it is registered. Activity shows which key signed an entry.

### Mac app

- The Touch ID prompt names what you are signing for, such as the result or the file.
- Clearing the approvers field while changing the sourcing policy is refused. Before, it made you the only approver.
- A job check's answer is shown only for the machine and tools it was asked about, and an import refuses a quantity the hub cannot hold before it creates the part.
- A refusal shows everything the hub said, in every sheet and page: each finding, and what to do next. Before, most of them cut "what to do next" to one line of capitals, about 37 letters on the quote panel.
- Quote statuses are read by one `lsh` process for all quotes, and only when the workspace or shop has changed or a quote has run out. Before, bringing the app forward started one process for every quote.
- A quote says which service it is for, standard or expedite, how many business days it takes and the estimated ship date: on its card, in the lists and in Copy summary. Before, an expedite quote looked like a dearer copy of the standard one.
- The Measured column says mm, and gives the figure in the requirement's own unit too, such as inches. It has enough decimals to show why a dimension is not met: 20.0214 against a limit of 20.021 no longer reads as 20.021.
- A cross-check whose two methods disagree says so in its message, with the difference. Before, it closed on a green "cross-checked it". Inspecting and making a new revision say it too when the inspection does not pass.
- A requirements or manufacturability check says "check again" once a requirement, a question, the inspection or the shop's machines and prices have changed after it. Before, a requirement confirmed after the check showed as met.
- The app asks before you lose work, and lists what would go: designs not saved to the harness, an open form, a running command or design agent. It asks when you quit, close the window, install an update, change workspace, or change page or theme from the menu.
- A machine, price book or sourcing policy that somebody else declared while your form was open is not overwritten: nothing is sent, and what you typed stays. A new machine under a name already declared is refused too.
- Print and Save as PDF read the setup sheet from the hub again first, and every page says when it was read. Before, a sheet could go to the machine from an answer read before a tool was measured again.
- The setup sheet names the frame a fixture's converted corners are in, such as machine coordinates. Before, their column was headed as the work offset's frame, which they are not.
- The app shows what others write to the workspace or the shop within a second or so, on every page. Before, it followed only design changes, so an inspection, a job run or a new price made elsewhere stayed hidden until you ran a command.
- Revising a machine or the price book keeps every declared field the form does not show, such as wall limits, lead times and physics pricing, and lists them. Before, a revision deleted them.
- A signing key belongs to the name it was made for. Settings says when the registered key is on another Mac, warns a sole approver before they register, and can revoke a key.
- One thing you ask for asks for Touch ID once, however many commands it takes, and drawing a part never asks.
- The unit picker for an STL file names each unit in words. Before, micrometres showed as "MM" beside "MM".
- The activity feed and Design tab read every segment of a tenant's log, so they keep seeing new events after the log passes 16 MiB.
- The Design tab says plainly that it needs Apple's Command Line Tools for Python, and how to install them, instead of failing behind a system dialog.

### Agents and contributors

- `AGENTS.md` is a map; build status lives in `docs/status.toml`.
- `bash scripts/check.sh` runs what CI runs, also on the Python 3.9 of Apple's Command Line Tools.
- `lsh commands` lists every command, flag, hub command and gateway tool; `schema/commands.json` is its checked-in copy.
- Recipes, a glossary and decision records are in `docs/`.
