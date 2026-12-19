#!/usr/bin/env python3
"""Drive the Lightspeed Harness: the lsh engine and a test copy of the Mac app.

Run from the repository root (or a worktree root):

    python3 .claude/skills/run-lightspeed-harness/driver.py <command> [args]

Commands:
    build                 build lsh (release) and the Mac app package
    seed                  make a fresh sample workspace with a shop, a part and a job that ran
    lsh <tenant> ARGS...  run the packaged lsh on the sample workspace, print its JSON
    launch [light|dark] [theme] [--open <route>] [--tab <tab>] [--sheet <sheet>] [--size WxH]
                          start the test copy of the app on the sample workspace, at a page,
                          a tab and a sheet when given, for example:
                          launch light studio --open job/job-face-plate-01 --tab gate
    go <section>          show a sidebar section (overview, parts, products, quotes,
                          shop, research, activity, tools, jobs)
    key <name> [cmd] [shift] [opt]
                          press one key in the app, for example: key v cmd opt (Verify Ledger)
    type <text>           type text into whatever has the keyboard in the app
    click <x> <y>         click at that point of the front window (a sheet first), in points
                          from its top left: half the pixels of its screenshot
    pick <n> <title>      choose the item starting with <title> in pop-up <n> of the front window
    focus <n>             put the keyboard in text field <n> of the front window, then use type
    scroll <fraction>     scroll the front window's largest scroll view, 0 top to 1 bottom
    controls              list the front window's pop-ups and text fields with their numbers
    ss <name>             save a screenshot of the app window (and of an open sheet as
                          <name>-sheet), print the paths
    quit                  stop the test copy
    all                   seed, launch, then screenshot every section

Everything it makes is under target/run-skill/ (git ignores target/).
The installed app in /Applications is never touched: the test copy has its
own bundle id, so it keeps its own settings.
"""
import json
import os
import shutil
import signal
import subprocess
import sys
import time
from pathlib import Path

REPO = Path(__file__).resolve().parents[3]
STATE = REPO / "target" / "run-skill"
APP = STATE / "Harness Test.app"
DATA = STATE / "data"
SHOTS = STATE / "screenshots"
STDERR = STATE / "app-stderr.log"
INSIDE = STATE / "inside.dylib"
INSIDE_REQUEST = STATE / "inside-request"
ZIP = REPO / "dist" / "Lightspeed-Harness.zip"
LSH = APP / "Contents" / "MacOS" / "lsh"
BUNDLE_ID = "com.lightspeedmetal.harness.test"
FIXTURES = REPO / "crates" / "harness-cli" / "tests" / "fixtures"
STEP = REPO / "crates" / "harness-geometry" / "tests" / "fixtures" / "block.step"
TENANT, SHOP, ACTOR = "acme", "shop", "mario"

SETUP_DRAFT = {"format": "lightspeed-setup-draft-1", "values": {
    "machine": "mill-1", "setup_id": "mill-1-setup-1", "profile_id": "mill-3x-v1", "profile_version": "1.0.0",
    "x_min": "-150", "x_max": "150", "x_margin": "2", "x_rate": "6000", "x_accel": "500",
    "y_min": "-150", "y_max": "150", "y_margin": "2", "y_rate": "6000", "y_accel": "500",
    "z_min": "-120", "z_max": "120", "z_margin": "2", "z_rate": "4000", "z_accel": "400",
    "min_rpm": "1000", "max_rpm": "18000", "max_power_kw": "3.5", "max_torque_nm": "4.5",
    "gauge_x": "0", "gauge_y": "0", "gauge_z": "90"}, "nose": [["0", "24"], ["20", "24"]]}
FORCES_DRAFT = {"format": "lightspeed-material-forces-draft-1", "values": {
    "forces": "al6061-t6-maker", "material": "6061-T6", "source": "maker_data", "reference": "Maker's table for 6061-T6",
    "kc1_1_n_mm2": "750", "kienzle_mc": "0.23", "radial_to_tangential_ratio": "0.35", "edge_force_n_per_mm": "5"}}

KEYCODES = {"a": 0, "delete": 51, "1": 18, "2": 19, "3": 20, "4": 21, "5": 23, "6": 22, "7": 26, "8": 28, "9": 25,
            "g": 5, "k": 40, "o": 31, "r": 15, "v": 9, "w": 13, "comma": 43, "return": 36, "escape": 53, "tab": 48,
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
    release = json.loads((FIXTURES / "job-release-records.json").read_text())
    for stock, spec in release["stock"].items():
        lsh(SHOP, "job", "declare-stock", stock, write(f"{stock}.json", spec))
    for fixture, spec in release["fixtures"].items():
        lsh(SHOP, "job", "declare-fixture", fixture, write(f"{fixture}.json", spec))
    # The sample job's machine fields as a person types them in the declare setup sheet.
    lsh(SHOP, "job", "setup-form", write("setup-draft.json", SETUP_DRAFT), "--declare")
    # The sample's own numbers, measured on mill-1, in the tool library.
    lsh(SHOP, "tooling", "record-cutting-data", "em10", write("cutting.json", {
        "material": "6061-T6", "machine": "mill-1", "truth": "measured", "source": "Trial T-12 on the plate fixture",
        "spindle_rpm": 10000, "feed_mm_min": 1200, "plunge_mm_min": 300, "stepdown_mm": 1, "stepover_mm": 5}))
    lsh(SHOP, "job", "material-form", write("forces-draft.json", FORCES_DRAFT), "--declare")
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


def launch(*args):
    """launch [light|dark] [theme] [--open <route>] [--tab <tab>] [--sheet <sheet>] [--size WxH]"""
    positional, options = [], {}
    rest = list(args)
    while rest:
        word = rest.pop(0)
        if word in ("--open", "--tab", "--sheet", "--size"):
            if not rest:
                die(f"{word} needs a value")
            options[word[2:]] = rest.pop(0)
        elif word.startswith("--"):
            die(f"unknown option {word}; launch takes --open, --tab, --sheet and --size")
        else:
            positional.append(word)
    appearance = positional[0] if positional else "light"
    theme = positional[1] if len(positional) > 1 else "studio"
    unpack_app()
    if not DATA.exists():
        die("no sample workspace. Run: driver.py seed")
    quit_app()
    window_size(options.get("size"))
    # macOS restores the window's last frame from saved application state, ahead of the frame in
    # the settings and the app's default size; -ApplePersistenceIgnoreState skips that.
    arguments = ["-dataRoot", DATA, "-tenant", TENANT, "-shopTenant", SHOP, "-actor", ACTOR,
                 "-interfaceTheme", theme, "-appearance", appearance, "-ApplePersistenceIgnoreState", "YES"]
    for option, key in (("open", "-openRoute"), ("tab", "-openTab"), ("sheet", "-openSheet")):
        if option in options:
            arguments += [key, options[option]]
    STDERR.unlink(missing_ok=True)
    sh("open", "-g", "-n", "--stderr", STDERR, "--env", f"DYLD_INSERT_LIBRARIES={inside_library()}",
       "--env", f"LSH_INSIDE_REQUEST={INSIDE_REQUEST}", APP, "--args", *arguments, check=True)
    for _ in range(40):
        if pid() and window_id():
            time.sleep(3)  # first paint, the first lsh reads and a sheet's first answer
            print(f"running, pid {pid()}, {appearance} {theme}" + "".join(f", --{k} {v}" for k, v in options.items()))
            if STDERR.exists():
                for line in STDERR.read_text().splitlines():
                    if line.startswith("Lightspeed Harness launch option:"):
                        print(line)
            return
        time.sleep(0.5)
    die("the app started no window in 20 s")


def window_size(size):
    """The test copy opens at its default size (1440 by 900 points, made smaller by macOS when the
    screen has less room) unless --size names another. The window's frame is kept in the test copy's
    own settings, so it is written or removed before each launch."""
    key = "NSWindow Frame main"
    if size is None:
        sh("defaults", "delete", BUNDLE_ID, key, capture_output=True)
        return
    try:
        width, height = (int(n) for n in size.lower().split("x"))
    except ValueError:
        die(f"--size {size}: give the window size in points as WIDTHxHEIGHT, for example 1080x680")
    sh("defaults", "write", BUNDLE_ID, key, f"40 40 {width} {height}", check=True)


def inside_library():
    """inside.swift beside this file, built the first time: loaded into the test copy only, it draws,
    clicks, chooses, focuses and scrolls from inside the app (see inside.swift)."""
    here = Path(__file__).parent
    sources = [here / "inside.swift", here / "inside_init.c"]
    if not INSIDE.exists() or INSIDE.stat().st_mtime < max(f.stat().st_mtime for f in sources):
        start = STATE / "inside_init.o"
        sh("xcrun", "clang", "-c", sources[1], "-o", start, check=True, capture_output=True)
        sh("xcrun", "swiftc", "-O", "-emit-library", sources[0], start, "-o", INSIDE, check=True, capture_output=True)
    return INSIDE


def inside(*words):
    """Sends one command to inside.swift in the running copy and returns its answer's lines."""
    request = "\t".join(str(w) for w in words)
    INSIDE_REQUEST.write_text(request + "\n")
    os.kill(running_pid(), signal.SIGUSR1)
    for _ in range(40):
        time.sleep(0.25)
        reply = INSIDE_REQUEST.read_text()
        if reply.startswith("ok") or reply.startswith("error"):
            break
    else:
        die("the app did not answer; launch it again with driver.py launch")
    lines = reply.strip().splitlines()
    if lines[0].startswith("error"):
        die(lines[0])
    return lines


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
    """Saves the main window, and a sheet open on it as <name>-sheet.png: a sheet is a window of its own.
    With the screen locked, screencapture reads no window of the app while a sheet is open; the
    windows are then drawn from inside the app by snap.swift."""
    wid = window_id()
    if not wid:
        die("the app has no window on screen")
    SHOTS.mkdir(parents=True, exist_ok=True)
    shots = [(wid, SHOTS / f"{name}.png")]
    sheet = hid("sheet", running_pid()).stdout.split()
    if sheet:
        shots.append((int(sheet[0]), SHOTS / f"{name}-sheet.png"))
    for _, path in shots:
        path.unlink(missing_ok=True)
    captured = all(sh("screencapture", "-x", "-o", "-l", window, path, capture_output=True).returncode == 0
                   for window, path in shots)
    if not captured:
        print("drawn from inside the app (screencapture could not read the window)")
        shots = [(None, Path(p)) for p in inside("snap", SHOTS / name)[1:]]
    for _, path in shots:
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
    elif command in ("click", "pick", "focus", "scroll", "controls"):
        if command == "pick" and len(rest) != 2:
            die("pick needs the pop-up's number and the start of the item's title, for example: pick 3 mill-1")
        if command == "click" and len(rest) != 2:
            die("click needs x and y in points from the front window's top left, half the pixels of its screenshot")
        if command in ("focus", "scroll") and len(rest) != 1:
            die(f"{command} needs one value")
        for line in inside(command, *rest):
            print(line)
        time.sleep(1.5)  # the hub's answer for the change, 0.35 s after it, and the redraw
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
