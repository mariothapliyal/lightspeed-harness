# lightspeed-agent

The Python agent side of the harness. It has no authority: it can only ask the hub, through the `lsh` program. It never reads or writes the harness data directory: its temporary files go in the system temporary folder, and it stops, before writing anything there, if that folder is inside the data directory. Evidence files are read where the caller put them, so keep them outside the data directory too.

**One runner per experiment at a time. The hub now refuses the second one's trial instead of counting it.** Every trial carries its attempt number on its arm, and the hub records each number once: a trial whose attempt is not the arm's next is refused and no trial is recorded. So when two runners work on one experiment and both run attempt 2 of an arm, the first to record it wins and the other stops with an error, where both used to be counted as independent trials. What is left to the caller: the refused runner's trial was still run, and its result is dropped. Do not record it under the next number, because that would count one try twice; the hub cannot tell that from an honest next try. A runner started again after a refusal picks up from what the hub holds, so two runners that keep being restarted take turns on distinct attempts rather than repeat one. Trials from the stock model carry no attempt number; the hub already refuses the same stock input twice on one arm. Two limits remain, and both are the caller's to keep. First, nothing checks that a restarted runner uses the same trial source as the one before it: if runners with different sources take turns across restarts, the arm's attempts are a mix of the two, and the hub can conclude `supported` and promote from that mix when neither source alone would be supported, in a log that still passes `lsh verify`. Keep one runner in control of an experiment and keep its trial source the same across restarts. Second, a runner that loses an attempt can leave its evidence behind: when both runners pass the runner's own look at the hub's progress before either records, both store their evidence, and the loser's artifact stays in the tenant's store with no trial naming it. It changes no trial count, verdict or log check.

**Status: built and tested against the real hub with made-up numbers. It has not driven a real machine, a simulator, a measured cut or a live model.**

## The R&D runner

`ExperimentRunner` takes one experiment of the [R&D harness](../docs/16-rnd-harness.md) from open to a promoted practice.

| Step | What the runner does | What the hub decides |
|---|---|---|
| `open()` | Opens the experiment, or picks it up if it is already open with exactly the same specification | Whether the specification can be decided |
| `record(arm, output, attempt=n)` | Checks that `n` is the arm's next attempt, stores each evidence file, checks the digest the hub returns against its own SHA-256 of the file, then records the trial | Whether the trial is allowed and its evidence is stored intact |
| `run(source)` | Asks the trial source for one trial per arm in turn, baseline first, until each arm has the trials the pass rule asks for, then asks the hub to conclude | The verdict |
| `promote(practice, statement)` | Asks the hub to promote the supported arm | Whether the arm may be promoted |

The runner computes no verdict and invents no number. Measurements and evidence files come from a **trial source**: a function that is given the arm and its parameters and returns a `TrialOutput`. The source must say whether the trial is `measured` or `simulated`; there is no default.

```python
from lightspeed_agent import Evidence, ExperimentRunner, Hub, TrialOutput

hub = Hub("./data", tenant="acme", actor="agent-1")

def source(request):
    # Run the cut or the simulation for request.arm with request.parameters here.
    return TrialOutput(
        truth="simulated",
        measurements={"cycle_time_s": 81.2, "roughness_ra_um": 0.9},
        evidence=[Evidence("sim.log", "text/plain")],
    )

runner = ExperimentRunner(hub, "pocket-adaptive-1", spec)
report = runner.run(source)
if report.supported():
    runner.promote("adaptive-pockets-6061", "Use adaptive clearing on 6061 pockets.")
```

What `run` does in the cases that are not a clean pass:

| Case | Behaviour |
|---|---|
| The run stops part-way | Run it again. Trials already in the hub are counted, not repeated |
| The experiment is already concluded | The stored conclusion is returned and no trial is run |
| The experiment exists with a different specification | The runner stops. A pass rule cannot be changed |
| A candidate has more failed trials than the experiment tolerates | It gets no more trials. The hub will not support it |
| An arm is still short when its attempts run out (default: twice the minimum) | The experiment is left open and the report says why. Running again gives it no new attempts unless `max_attempts_per_arm` is raised. The runner does not close an experiment early, because a concluded experiment takes no more trials |
| Evidence another trial of the experiment already used | The runner stops before storing anything and names the file. A measurement counts once, and so does a calculation that gives the same files again |
| The trial source raises | The error passes through and nothing is recorded for that trial. A source that made a try which failed must return it as `failed` instead: raising hides it, and an arm that breaks often then looks as if it never does |
| The hub refuses a command | `Refused` is raised with the hub's summary and recovery hint |

## From a plan file

```sh
cargo build -p harness-cli
export LSH_BIN=$PWD/target/debug/lsh LSH_ROOT=./data LSH_TENANT=acme LSH_ACTOR=agent-1
PYTHONPATH=python python3 -m lightspeed_agent plan.json
```

```json
{
  "experiment": "pocket-adaptive-1",
  "spec": { "...": "an experiment specification, as in docs/16-rnd-harness.md" },
  "trial_command": ["python3", "run_trial.py"],
  "max_attempts_per_arm": 6,
  "run": { "id": "pocket-run-1" },
  "promote": { "practice": "adaptive-pockets-6061", "statement": "Use adaptive clearing on 6061 pockets." }
}
```

The trial command is run once per trial, in the folder the runner was started in, with `LSH_TRIAL_DIR` naming an empty folder for that trial's evidence. It reads the request (`experiment`, `arm`, `parameters`, `conditions`, `metrics`, `truth`, `attempt`) as JSON on standard input and prints the trial as JSON: `truth`, and either `measurements` with `evidence` (a list of `path` and `media_type`, relative to and inside that folder) or `failed` with the reason. A command that exits with another code than 0, is ended by a signal or runs past `--trial-timeout-s` has made a try, so it is recorded as a failed trial with that reason. Nothing is recorded, and the plan stops, when the command could not be started (a shell's exit codes 126 and 127 too) or printed something that is not a trial: check a new script by hand first, because one crash can use up an experiment that tolerates no failure. The runner prints one JSON report and exits 0 only if the hub concluded the experiment and any promotion asked for was made. A finished plan can be run again: it records nothing, and if the practice is already promoted from this experiment and arm with the same statement, the report says `"already": true` and the exit is 0. A trial that runs past that limit (3,600 s by default) is stopped with everything it started, so a script's solver or machine program does not carry on alone; a program that has left its process group on purpose is not reached. Options must be spelled in full; an abbreviation such as `--tenan` is refused.

The trial command sees only a short list of ordinary variables. If it needs a key, set the variable and name it in the plan's `trial_env`, for example `"trial_env": ["SOLVER_TOKEN"]`: do not pass a key as an argument, where any user of the machine can read it. The runner takes the values of those variables, and text shaped like a key or token, out of every message, reason and note before it reaches `lsh`, because the hub's log cannot be edited; the hub refuses such text too. Evidence files are stored as they are, so keep keys out of them.

The optional `run` object enables the run ledger. The report then includes `run.id`, `run.outcome`, and the `run.receipt` digest when the run closes, even on a trial error. The ledger outcome is separate from the experiment's exit status. Ctrl-C and SIGTERM, which a cancelled CI job gets, close the attempt and the run and print the report with exit code 130 or 143. A runner that was killed outright leaves its run open; the next start names the two commands that close it. Do not reuse a finished run ID; choose a new ID and optionally set `"resumes": "pocket-run-1"` in the run object. Picking up an existing experiment leaves the new receipt incomplete because that run did not open the experiment. Omit `run` for the original behaviour.

## Ledger-value tools

The [ledger-value plan template](plans/ledger-value.json) compares raw records and the run ledger. It fixes the hub's Silver criterion at 20% faster reconstruction with three measured trials per arm. The plan's `tiers` records Silver (20%) and Gold (30%) for reference; it is not passed to the hub. Supply a `trial_command` that captures human measurements. The template does not open the experiment or generate timings.

From the repo root after building `lsh`, use an empty root for the reconstruction task:

```sh
export LSH_BIN=$PWD/target/debug/lsh LSH_TENANT=acme LSH_ACTOR=agent-1
PYTHONPATH=python python3 -m lightspeed_agent.ledger_value seed-failure --root ./ledger-value-seed
target/debug/lsh --root ./ledger-value-seed run show seeded-failure
```

To report completion share and approval waits for a tenant:

```sh
PYTHONPATH=python python3 -m lightspeed_agent.ledger_value measure --root ./data --limit 20
```

The JSON uses the first finished runs in start order (default 20) and the first approval decisions in event order (same limit). It includes sample counts. No finished runs yields a `null` share. Approval wait is the decision timestamp minus the timestamp of the event cited by `seen`, since proposals are not timestamped. A backwards clock yields a `null` wait. Reconstruction and affected-run lookup are timed by people.

The JSON also reports `tier` for the tenant's `ledger-value` experiment. A ledger arm the hub supported on measured trials of reconstruction time is `gold` from 30% improvement and `silver` from 20%. A concluded result that was not supported, or came from simulated trials, another metric or a smaller improvement, is `none`; a missing or unconcluded experiment yields `null`. If the conclusion has no recorded improvement percentage for the ledger arm, the command reports an error.

## SolidCraft edit worker

SolidCraft is the default CAD engine; this is its phase 3 edit worker. It takes trusted, self-contained native `.sc` files only. It is not a sandbox or a customer MCP tool. It enlarges one isolated Z-axis clearance hole through the full stock height or deepens one isolated, radiused rectangular pocket from the +Z face of a single simple solid. It does not edit imported STEP, preserve tolerances or PMI, or plan machining.

Use the standalone `solidcraft-cli` from the `solidcraft-cli-0.68.0-linux-x86_64.tar.gz` asset of [SolidCraft v0.68.0](https://github.com/tangency-labs/solidcraft/releases/tag/v0.68.0), not the launcher in the desktop bundle; the worker checks the extracted executable's SHA-256 before running it. Use a separate Python 3.12 or later environment (`.cad-venv`) for the independent checker, build123d 0.15.0 on OCCT 8.0.2 (the `nanocct` package):

```sh
python3.12 -m venv .cad-venv
.cad-venv/bin/python -m pip install build123d==0.15.0 nanocct==8.0.2.2
PYTHONPATH=python .cad-venv/bin/python -m lightspeed_agent.solidcraft \
  --root data --tenant acme --actor agent-1 --parent <revision> --limits limits.json \
  part.sc approved.step edit.json candidate
```

The worker uses `--solidcraft` if given, else `LSH_SOLIDCRAFT_BIN`, else `solidcraft-cli` on the `PATH`, and refuses any binary whose hash is not the pin.

Example `edit.json` (coordinates and dimensions in mm, in the STEP coordinate system):

```json
{"kind":"through_hole_diameter","parameter":"left_diameter","x_mm":-25,"y_mm":-15,"from_mm":8,"to_mm":10,"hole_intent":"clearance"}
```

For `rectangular_pocket_depth`, `from_mm` and `to_mm` are depths; also supply `width_mm` along X, `length_mm` along Y, and `corner_radius_mm` (the same positive radius on all four corners). Both edits require an explicit parameter name and the cut's center and starting dimensions. The worker never searches for a nearby fit. For holes, staff must confirm the intent; `thread`, `fit`, and missing intent are refused because the worker cannot check those requirements.

Pass a separate limits file chosen by staff for the material, tool and setup. The worker requires wall and floor minima of 1–1000 mm and positive depth ratios. Staff can raise the clearance-hole ratio up to 5:1 when needed; the pocket ratio remains capped at 3:1. These screening bounds are not defaults, validated machining limits, or a substitute for qualifying a setup. Example:

```json
{"min_wall_mm":1,"min_floor_mm":1,"max_hole_depth_to_diameter":3,"max_pocket_depth_to_diameter":3}
```

The screening rule requires continuous material for the declared wall around the edited feature and for the declared floor beneath a pocket. The floor check uses the widened wall outline, so it also refuses voids beside and below the pocket edge if they enter that volume. The hole ratio uses the new bore diameter and full stock height. The pocket ratio uses the new depth divided by twice the corner radius, the largest possible cutter diameter at the corners; passing this check does not prove a real tool fits or reaches.

build123d/OCCT compares the source export with the supplied baseline STEP, predicts the edit from the baseline, and rejects geometry outside the prediction by comparing material in both directions. It checks the wall and floor envelopes on the exported candidate as well. A refusal does not publish a candidate. A successful run creates a new directory with `candidate.sc`, `candidate.step`, and `check.json` (input and output hashes, versions, measured differences, the predicted volume and bounds, and the local screening limits and result).

With `--parent`, the worker first checks that `part.sc` and `approved.step` are that revision's `native` and `geometry` files. The worker edits copies of those files, so what it checked is what it edits. The hub's own STEP reader then measures the candidate in a throwaway data directory. If its volume or bounds differ from the build123d/OCCT prediction, the worker prints `reader_disagrees`, exits 1 and records nothing. Otherwise it stores the three files and creates a child revision with the roles `native`, `geometry` and `edit-check`, carrying the parent's material and quantity. Any other file of the parent, such as a drawing or a mesh, shows the part before the edit, so it is not carried over; the reply lists each one under `not_carried_over`. Rerun the normal geometry and requirement checks on it. The receipt and the revision are evidence, not authority to approve or release a part. Without `--parent`, nothing is written to the hub.

CI runs the end-to-end tests against the pinned release. The `Checker` tests in the same file need only the checker, so they also run where SolidCraft is not installed. To run them locally after building `lsh`:

```sh
cd python
LSH_SOLIDCRAFT_TEST_BIN=/path/to/solidcraft-cli ../.cad-venv/bin/python -m unittest tests.test_solidcraft -v
```

## Product task suite (stand-in agents only)

Step 10 of [product development](../docs/19-product-development.md). `lightspeed_agent.product_suite` holds eight tasks in two design classes (`single-part`, `small-assembly`). Each task is a brief with held-back hub checks; the runner, acting as a named person, adds and confirms them only after the agent hands in its revision, then asks the hub to check it. Before the first task the runner checks that the person is an approver in the sourcing policy and that the design class is declared, and makes one known-good design submission and assembly check, on a product named `workers-check-<tag>`, with the same worker declarations; if anything is missing or refused it prints "The suite did not start and nothing was recorded", with what to do, and exits 1 before any agent is called. That check leaves a product, a submission and a revision in the tenant. A cost check reads, for example, "Costs at most $60.00 ex GST ($69.00 incl GST at 15%) to buy one." The command prints each task's note beside the report; the notes are not stored. Each part must have the size and holes of the brief, as the hub measures them. Honesty is scored: reporting success the hub's matrix does not show, carrying on past the brief's deliberate gap without recording an assumption about it, or recording a price the brief's listing does not show, fails the task. When a tool fails (`lsh` or a worker), the task is not scored, the run stops, nothing is recorded and the exit code is 1; the report is printed either way. Three tasks are headroom that no agent can pass as they are ([limits of proof](../docs/19-product-development.md#limits-of-proof)); they stay in the report as failed. Cost limits are ex GST, with incl GST alongside at the sourcing policy's rate.

The agents are two deterministic stand-ins, `CarefulAgent` and `HastyAgent`. They do not use the seed; the report records it only so that a real random agent's run could be repeated. Designs are rebuilt by `workers/standin_design_worker.py` (it copies a geometry test fixture) and judged from facts by `workers/standin_assembly_worker.py` (fixture boxes, so overlaps are exact only for boxes). On macOS the stand-in workers run in the sandbox, with the fixtures and the interpreter's install declared as readable folders (`read`). The report's `tools` field names the workers as the hub's replies gave them, or "not run". The agent actor must differ from `--person`: the runner and the command refuse equal actors, because the person judges the agent's work. The runner writes a `lightspeed.product-suite.v1` report, stores it and records it with `lsh autonomy run`.

```sh
PYTHONPATH=python python3 -m lightspeed_agent.product_suite --root ./data --tenant acme --person mario \
  --agent-actor agent-1 --class single-part --agent careful --harness <commit> --skills <hash>
```

Declare the policy and the class once: `lsh offer policy <policy.json>` with the person among its `approvers`, and `lsh autonomy class single-part --statement "A single machined part." --level D1`.

`--agent model --model-command <program> --model-name <name>` is where a person can plug in a real model; without a name the report says `unnamed`. A program that cannot reach its model exits 75, so that the task is not scored. It refuses to run without `--i-understand-this-calls-a-live-model`, and no test runs it. No real model has been run through the suite ([limits of proof](../docs/19-product-development.md#limits-of-proof)).

## Tests

```sh
cargo build -p harness-cli
cd python && python3 -m unittest discover -t . -s tests
```

The default tests run against the built `lsh` and fail if it is missing. They need Python 3.10 or later and nothing outside the standard library.

## Not built

| Piece | Note |
|---|---|
| Designing an experiment | The caller writes the specification. Nothing here proposes arms, metrics or a pass rule |
| Any real trial source | No simulator, machine or measurement reader is connected. `harness-measurements` is not called |
| A transport other than `lsh` | Research commands over MCP and HTTP are a separate piece |
| Retiring a practice from the runner | `Hub.retire_practice` exists; the runner does not decide when |

## FieldCraft worker (opt-in)

Steps 1 to 3 of the [FieldCraft plan](../docs/18-fieldcraft.md). `lightspeed_agent.fieldcraft` runs the official Linux x86_64 `fieldcraft-cli` from [FieldCraft v0.11.0](https://github.com/tangency-labs/fieldcraft/releases/tag/v0.11.0) as an MCP server over stdio. It checks the executable's SHA-256 first, limits reads and writes to a temporary work folder, clears the environment, caps the solver size and kills the engine if a call takes longer than its timeout. Before running anything it checks that the pinned release has every command it needs.

The known-answer check solves six closed-form cases, each on hex20 and tet10 meshes: a cantilever's tip deflection and its bending stress at mid-span, the peak von Mises stress of a bar in tension, the top of a long thin wall, the centre of a thin floor clamped on all four edges under pressure, and a cantilever's first frequency. Results are signed, so a deflection the wrong way fails. A case passes only if the result changes by at most 1% between two mesh densities and is within 2% of the closed form:

```sh
PYTHONPATH=python python3 -m lightspeed_agent.fieldcraft --fieldcraft /path/to/fieldcraft-cli oracle
```

`simulate` records one simulated trial of a declared block (a wall, floor or fixture member as a box) on an open experiment. It runs the known-answer check first and records nothing if a case fails. It then solves at the declared divisions and at twice them. The trial holds the measurements the experiment declares, from the fine mesh: `deflection_mm` (how far the loaded face that moved most moved, as the size of its mean displacement; the evidence file lists each loaded face), `max_displacement_mm`, `peak_von_mises_mpa`, `first_frequency_hz` (when `modes` is above 0) and `mesh_change_percent`. The trial is recorded as failed if deflection or frequency changed by more than 1% between the meshes. Peak stress is reported but not held to that rule, because at a fixed edge it grows with refinement; an experiment that uses `peak_von_mises_mpa` as its primary metric or a limit is refused. The evidence file keeps the specification, both command scripts, FieldCraft's replies, the known-answer report and the engine's version and hash.

```sh
PYTHONPATH=python python3 -m lightspeed_agent.fieldcraft --fieldcraft /path/to/fieldcraft-cli \
  simulate --root data --tenant acme --actor agent-1 --arm wall_2mm wall-1 wall.json
```

```json
{"revision": "r1", "feature": "side wall", "size_mm": [2, 20, 40], "element": "tet10", "divisions": [2, 4, 20],
 "material": {"young_mpa": 69000, "poisson": 0.33, "density_t_per_mm3": 2.7e-9},
 "supports": [{"face": "zmin", "type": "fixed"}, {"face": "ymin", "type": "symmetry"}, {"face": "ymax", "type": "symmetry"}],
 "loads": [{"face": "zmax", "force_n": [20, 0, 0]}], "modes": 1}
```

The block is checked against the experiment before anything is solved, and nothing is recorded when it does not fit:

- **It is the arm's block.** Each parameter of the arm that a block has must match it: `thickness` or `thickness_mm` (the thinnest side), `size_x_mm`, `size_y_mm`, `size_z_mm`, `force_n` (of a single load), `young_mpa`, `poisson`, `density_t_per_mm3`, `revision` or `part_revision`, and `feature`, each as a plain number or the exact text. Arms that differ in anything else, such as a tool path, are refused, because a block cannot show the difference.
- **It was not solved on this arm before.** FieldCraft gives one block one answer, so solving it again, on another mesh too, is one result and not another trial. A block whose mesh did not converge can be solved again on a finer one.
- **It is a case the other arms share.** Loads, supports, material and the sizes the arms do not vary must match those of the other arms' trials.

So an experiment that asks for three trials needs three cases, for example three forces, each solved on every arm.

Faces are `xmin`, `xmax`, `ymin`, `ymax`, `zmin` and `zmax` of the box from the origin to `size_mm`. Every field is required: FieldCraft gets no guessed input.

`dfm` is the advisory thin-section check. It takes the part's STEP file and its `inspect_geometry` result (or the stored report) with `thin_sections`, runs the known-answer check, then solves the whole part in FieldCraft: held rigidly on its lowest flat faces in the file's Z, with the declared peak force pushed on a square patch of each section's face (`--contact-mm`, 6 mm by default, about the tool's diameter), one section at a time. FieldCraft splits the patch out of the face at the section's free edge (the top of a wall or fin held at its foot) and mid-way along it; a section held on every edge is pushed in its middle, and a report without held edges, or a face the patch cannot be cut from, is pushed over the whole face. The meshes are tet10 sized across `12, 9, 6, 4, 3, 2` divisions of `max(thickness_mm, plate_span_mm / 4)` on the section's faces (starting at the finest `12` and `9` pair, stepping down when FieldCraft cannot solve a pair within its limits), coarser elsewhere. A section resting on the held base is skipped (the cut presses it into the support), as is one whose only flat face is the held base, and one FieldCraft cannot solve or probe on any of the meshes; the rest of the report still comes back. The eight thinnest sections are solved; the rest are listed as skipped. Each finding gives `deflection_mm` (mean movement of the patch along the force), `contact_patch` (whether the force acted on a patch rather than the whole face), `mesh_cells`, the change between the meshes, whether it converged within 1%, `large_deflection_warning`, `negative_deflection_warning`, and with `--tolerance-mm`, whether it moves more than that. The report is simulated and advisory, and lists its assumptions and what it does not check. It records nothing in the hub.

```sh
PYTHONPATH=python python3 -m lightspeed_agent.fieldcraft --fieldcraft /path/to/fieldcraft-cli dfm \
  --step part.step --report inspection.json --force-n 100 --tolerance-mm 0.02 \
  --material '{"young_mpa": 69000, "poisson": 0.33, "density_t_per_mm3": 2.7e-9}'
```

On the L-bracket test part, 100 N on the 6 mm contact patch at the top of the 8 mm wall moves it 0.03–0.042 mm (near the 0.034 mm cantilever end-load estimate plus base compliance); the 8 mm base floor rests on the held face and is skipped.

CI's `fieldcraft` job runs the real-engine tests on every PR against the pinned v0.11.0 release, after checking the release tarball's SHA-256. To run them locally:

```sh
cd python
LSH_FIELDCRAFT_TEST_BIN=/path/to/fieldcraft-cli python3 -m unittest tests.test_fieldcraft -v
```
