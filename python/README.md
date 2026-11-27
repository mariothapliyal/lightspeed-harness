# lightspeed-agent

The Python agent side of the harness. It has no authority: it can only ask the hub, through the `lsh` program. It never reads or writes the harness data directory: its temporary files go in the system temporary folder, and it stops, before writing anything there, if that folder is inside the data directory. Evidence files are read where the caller put them, so keep them outside the data directory too.

**One runner per experiment at a time, and the caller must enforce it: nothing in the runner or the hub does.** Two runners on one experiment both record the same attempts, because the hub takes no attempt identity. The hub then counts the repeated trials as independent ones, so it can conclude `supported` and promote a practice that one run's trials would not support. The log still passes `lsh verify`, so nothing flags the result afterwards. Writers to one tenant take turns through the hub's lock on that tenant's event log, which keeps the log intact and makes runners on different experiments safe; it does not make two runners on one experiment safe.

**Status: built and tested against the real hub with made-up numbers. It has not driven a real machine, a simulator, a measured cut or a live model.**

## The R&D runner

`ExperimentRunner` takes one experiment of the [R&D harness](../docs/16-rnd-harness.md) from open to a promoted practice.

| Step | What the runner does | What the hub decides |
|---|---|---|
| `open()` | Opens the experiment, or picks it up if it is already open with exactly the same specification | Whether the specification can be decided |
| `record(arm, output)` | Stores each evidence file, checks the digest the hub returns against its own SHA-256 of the file, then records the trial | Whether the trial is allowed and its evidence is stored intact |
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
| The trial source raises | The error passes through. Nothing is recorded for that trial |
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
  "promote": { "practice": "adaptive-pockets-6061", "statement": "Use adaptive clearing on 6061 pockets." }
}
```

The trial command is run once per trial, in the folder the runner was started in, with `LSH_TRIAL_DIR` naming an empty folder for that trial's evidence. It reads the request (`experiment`, `arm`, `parameters`, `conditions`, `metrics`, `truth`, `attempt`) as JSON on standard input and prints the trial as JSON: `truth`, and either `measurements` with `evidence` (a list of `path` and `media_type`, relative to and inside that folder) or `failed` with the reason. The runner prints one JSON report and exits 0 only if the hub concluded the experiment and any promotion asked for was made. A finished plan can be run again: it records nothing, and if the practice is already promoted from this experiment and arm with the same statement, the report says `"already": true` and the exit is 0. Options must be spelled in full; an abbreviation such as `--tenan` is refused.

## Tests

```sh
cargo build -p harness-cli
cd python && python3 -m unittest discover -t . -s tests
```

The tests run against the built `lsh` and fail if it is missing. It needs Python 3.10 or later and nothing outside the standard library.

## Not built

| Piece | Note |
|---|---|
| Designing an experiment | The caller writes the specification. Nothing here proposes arms, metrics or a pass rule |
| Any real trial source | No simulator, machine or measurement reader is connected. `harness-measurements` is not called |
| A transport other than `lsh` | Research commands over MCP and HTTP are a separate piece |
| Retiring a practice from the runner | `Hub.retire_practice` exists; the runner does not decide when |
