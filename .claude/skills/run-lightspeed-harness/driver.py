#!/usr/bin/env python3
"""Drive the Lightspeed Harness: the lsh engine and a test copy of the Mac app.

Run from the repository root (or a worktree root):

    python3 .claude/skills/run-lightspeed-harness/driver.py <command> [args]

Commands:
    build                 build lsh (release) and the Mac app package
    seed                  make a fresh sample workspace with a shop, a part and a job that ran
    lsh <tenant> ARGS...  run the packaged lsh on the sample workspace, print its JSON
    launch [light|dark] [theme]
                          start the test copy of the app on the sample workspace
    go <section>          show a sidebar section (overview, parts, products, quotes,
                          shop, research, activity, tools, jobs)
    key <name> [cmd] [shift] [opt]
                          press one key in the app, for example: key v cmd opt (Verify Ledger)
    type <text>           type text into whatever has the keyboard in the app
    ss <name>             save a screenshot of the app window, print its path
    quit                  stop the test copy
    all                   seed, launch, then screenshot every section

Everything it makes is under target/run-skill/ (git ignores target/).
The installed app in /Applications is never touched: the test copy has its
own bundle id, so it keeps its own settings.
"""
import json
import os
import shutil
import subprocess
import sys
import time
from pathlib import Path

REPO = Path(__file__).resolve().parents[3]
STATE = REPO / "target" / "run-skill"
APP = STATE / "Harness Test.app"
DATA = STATE / "data"
SHOTS = STATE / "screenshots"
ZIP = REPO / "dist" / "Lightspeed-Harness.zip"
LSH = APP / "Contents" / "MacOS" / "lsh"
BUNDLE_ID = "com.lightspeedmetal.harness.test"
FIXTURES = REPO / "crates" / "harness-cli" / "tests" / "fixtures"
STEP = REPO / "crates" / "harness-geometry" / "tests" / "fixtures" / "block.step"
TENANT, SHOP, ACTOR = "acme", "shop", "mario"

KEYCODES = {"1": 18, "2": 19, "3": 20, "4": 21, "5": 23, "6": 22, "7": 26, "8": 28, "9": 25,
            "k": 40, "o": 31, "r": 15, "v": 9, "w": 13, "comma": 43, "return": 36, "escape": 53, "tab": 48,
            "space": 49, "down": 125, "up": 126, "left": 123, "right": 124}
# View menu order in macos/App/LightspeedHarness.swift, not sidebar order.
SECTION_KEYS = {"overview": "1", "parts": "2", "products": "3", "quotes": "4", "shop": "5",
                "research": "6", "activity": "7", "tools": "8", "jobs": "9"}


def die(message):
    sys.exit(f"driver: {message}")


def sh(*args, **kw):
    return subprocess.run([str(a) for a in args], **kw)


def unpack_app():
    """A copy of the built app with its own bundle id, signed again."""
    if not ZIP.exists():
        die(f"{ZIP} is missing. Run: driver.py build")
    if APP.exists() and APP.stat().st_mtime >= ZIP.stat().st_mtime:
        return
    quit_app()
    shutil.rmtree(APP, ignore_errors=True)
    unzip = STATE / "unzip"
    shutil.rmtree(unzip, ignore_errors=True)
    unzip.mkdir(parents=True)
    sh("ditto", "-x", "-k", ZIP, unzip, check=True)
    (unzip / "Lightspeed Harness.app").rename(APP)
    shutil.rmtree(unzip)
    sh("/usr/libexec/PlistBuddy", "-c", f"Set :CFBundleIdentifier {BUNDLE_ID}", APP / "Contents" / "Info.plist", check=True)
    sh("codesign", "--force", "--deep", "-s", "-", APP, check=True, capture_output=True)
    os.utime(APP)


def lsh(tenant, *args, check=True):
    """Runs lsh on the sample workspace. Returns (exit code, parsed JSON or text)."""
    unpack_app()
    done = sh(LSH, "--root", DATA, "--tenant", tenant, "--actor", ACTOR, "--shop", SHOP, *args,
              capture_output=True, text=True)
    try:
        value = json.loads(done.stdout)
    except ValueError:
        value = done.stdout + done.stderr
    if check and done.returncode != 0:
        die(f"lsh {' '.join(map(str, args))} exited {done.returncode}:\n{json.dumps(value, indent=1) if not isinstance(value, str) else value}")
    return done.returncode, value


def write(name, value):
    path = STATE / "seed" / name
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value))
    return path


def seed():
    """The same records crates/harness-cli/tests/job.rs makes, through lsh."""
    quit_app()
    shutil.rmtree(DATA, ignore_errors=True)
    DATA.mkdir(parents=True)
    records = json.loads((FIXTURES / "job-shop-records.json").read_text())
    profile = write("mill.json", {"name": "mill-1", "travel_mm": [400, 300, 300], "materials": ["6061-T6"],
                                  "tools": [{"diameter_mm": 10, "reach_mm": 30}]})
    capacity = write("capacity.json", {"changer": "automatic", "stations": 6, "spindle_interface": "BT30"})
    lsh(SHOP, "declare-machine-profile", profile)
    lsh(SHOP, "tooling", "define-cutter", "em10", write("em10.json", records["cutter"]))
    lsh(SHOP, "tooling", "define-holder", "bt30-er", write("holder.json", records["holder"]))
    lsh(SHOP, "tooling", "assemble", "em10-a", write("em10-a.json", records["assembly"]))
    lsh(SHOP, "tooling", "declare-capacity", "mill-1", capacity)
    lsh(SHOP, "tooling", "load", "em10-a", "--machine", "mill-1", "--station", "1")
    m = records["measurement"]
    lsh(SHOP, "tooling", "measure", "em10-a", "--gauge-length", m["gauge_length_mm"], "--diameter", m["diameter_mm"],
        "--method", m["method"], "--instrument", m["instrument"])
    lsh(TENANT, "create-part", "plate", "Plate")
    _, added = lsh(TENANT, "add-artifact", STEP, "--media-type", "model/step")
    _, created = lsh(TENANT, "create-revision", "plate", "--artifact", f"geometry={added['artifacts'][0]}",
                     "--material", "6061-T6", "--quantity", "1")
    revision = created["metadata"]["revision"]
    job = json.loads((FIXTURES / "job-face-plate.json").read_text())
    job["manifest"]["revision"] = revision
    lsh(TENANT, "job", "import", write("job.json", job))
    _, ran = lsh(TENANT, "job", "run", "job-face-plate-01")
    result = ran["metadata"]["result"]
    code, gate = lsh(TENANT, "job", "gate", result, check=False)
    print(f"seeded {DATA}")
    print(f"  part plate revision {revision}")
    print(f"  job job-face-plate-01 result {result}")
    print(f"  gate exit {code} (3 means not passed): {gate.get('summary') if isinstance(gate, dict) else gate}")


def pid():
    found = sh("pgrep", "-f", f"{APP}/Contents/MacOS/LightspeedHarness", capture_output=True, text=True).stdout.split()
    return int(found[0]) if found else None


def quit_app():
    running = pid()
    if running:
        sh("kill", running)
        for _ in range(20):
            if not pid():
                break
            time.sleep(0.2)


def launch(appearance="light", theme="studio"):
    unpack_app()
    if not DATA.exists():
        die("no sample workspace. Run: driver.py seed")
    quit_app()
    sh("open", "-g", "-n", APP, "--args", "-dataRoot", DATA, "-tenant", TENANT, "-shopTenant", SHOP,
       "-actor", ACTOR, "-interfaceTheme", theme, "-appearance", appearance, check=True)
    for _ in range(40):
        if pid() and window_id():
            time.sleep(2)  # first paint and the first lsh reads
            print(f"running, pid {pid()}, {appearance} {theme}")
            return
        time.sleep(0.5)
    die("the app started no window in 20 s")


def hid(*args):
    """The key and window helper, built from hid.swift beside this file the first time."""
    tool = STATE / "hid"
    source = Path(__file__).with_name("hid.swift")
    if not tool.exists() or tool.stat().st_mtime < source.stat().st_mtime:
        sh("xcrun", "swiftc", "-O", source, "-o", tool, check=True, capture_output=True)
    return sh(tool, *args, capture_output=True, text=True)


def running_pid():
    running = pid()
    if not running:
        die("the test copy is not running. Run: driver.py launch")
    return running


def window_id():
    out = hid("window", running_pid()).stdout.split()
    return int(out[0]) if out else None


def key(name, *modifiers):
    """One key press, posted to the app's process: it need not be in front."""
    if name not in KEYCODES:
        die(f"unknown key {name}; one of {', '.join(KEYCODES)}")
    done = hid("key", running_pid(), KEYCODES[name], *modifiers)
    if done.returncode != 0:
        die(f"key {name} failed: {done.stderr.strip()}")
    time.sleep(1.5)


def type_text(text):
    hid("type", running_pid(), text)
    time.sleep(1)


def go(section):
    if section not in SECTION_KEYS:
        die(f"unknown section {section}; one of {', '.join(SECTION_KEYS)}")
    key(SECTION_KEYS[section], "cmd")


def ss(name):
    wid = window_id()
    if not wid:
        die("the app has no window on screen")
    SHOTS.mkdir(parents=True, exist_ok=True)
    path = SHOTS / f"{name}.png"
    sh("screencapture", "-x", "-o", "-l", wid, path, check=True)
    if not path.exists() or path.stat().st_size < 10_000:
        die(f"{path} is missing or nearly empty; screen recording may not be allowed for this terminal")
    print(path)


def main():
    args = sys.argv[1:]
    if not args or args[0] in ("-h", "--help", "help"):
        print(__doc__)
        return
    command, rest = args[0], args[1:]
    STATE.mkdir(parents=True, exist_ok=True)
    if command == "build":
        env = dict(os.environ, PATH=f"{Path.home()}/.cargo/bin:{os.environ['PATH']}")
        sys.exit(sh("bash", REPO / "scripts" / "build_mac_app.sh", env=env).returncode)
    elif command == "seed":
        seed()
    elif command == "lsh":
        code, value = lsh(rest[0], *rest[1:], check=False)
        print(value if isinstance(value, str) else json.dumps(value, indent=1))
        sys.exit(code)
    elif command == "launch":
        launch(*rest)
    elif command == "go":
        go(rest[0])
    elif command == "key":
        key(rest[0], *rest[1:])
    elif command == "type":
        type_text(rest[0])
    elif command == "ss":
        ss(rest[0])
    elif command == "quit":
        quit_app()
    elif command == "all":
        seed()
        launch(*rest)
        for section in SECTION_KEYS:
            go(section)
            ss(section)
    else:
        die(f"unknown command {command}; try: driver.py help")


if __name__ == "__main__":
    main()
