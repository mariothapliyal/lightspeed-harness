---
title: "Getting started with the Lightspeed Harness"
status: Current
last_updated_utc: "2026-12-20"
---

# Run the Lightspeed Harness on your laptop

## Download and open the app

You need a Mac with an Apple chip (M1 or newer) and macOS Ventura 13 or later. You don’t need Terminal, an AI account, or an API key.

1. Sign in to GitHub and open the [Lightspeed Harness releases](https://github.com/mariothapliyal/lightspeed-harness/releases). Under **Assets**, download **Lightspeed-Harness.zip** (not the source code). If someone shares a preview from GitHub Actions instead, double-click the downloaded ZIP to get **Lightspeed-Harness.zip** inside.
2. Double-click **Lightspeed-Harness.zip** to unpack it (Safari may already have done this). Drag **Lightspeed Harness** into **Applications**, then open it from Applications in Finder.
3. The first time, macOS may stop it because Apple hasn’t verified the developer. If that happens and you trust where you got the app, dismiss the warning, then go to **System Settings → Privacy & Security**, scroll to **Security**, and click **Open Anyway**. Confirm by clicking **Open Anyway** (or **Open**) and enter your Mac administrator password if asked. On older macOS versions, you can also Control-click the app in Finder and choose **Open**.
4. Click **Try the sample**, then **Import and inspect**. The part opens on its **Inspect** step: the drawing shows balloon 1 on a ⌀20 through hole, and the **Characteristics** table lists it with the 100 × 60 × 10 mm envelope. To use your own file, click **Import part** and pick a STEP or STL file. For STL, select the unit used when the file was exported; the app never guesses it.
5. Work through the steps across the top of the part: **Requirements** (record and confirm what the part must meet), **Manufacturability** (checks against the machines declared under **Shop**) and **Quote**. A quote needs a confirmed requirement, a passing manufacturability check and a declared price book.

**Products** (in the sidebar) is for something made of several items: made parts, bought items and sub-assemblies. Click **New product**, give it a name (the identifier is filled in from the name, and you can change it) and, if you have one, a parts list file (CSV, Markdown or `bom.toml`). The tabs, BOM, COST, SOURCING, BUILD and REQUIREMENTS, show the parts list, the cost at a build quantity, supplier offers, a build checklist and the product's requirements. A cost stays marked incomplete until every line has a price; the app never fills one in.

The app keeps its data in `~/Library/Application Support/Lightspeed Harness`. It doesn’t change your original file, connect to an X1, or send instructions to any machine.

To change how the app looks, open **Settings → Appearance** or use **View → Interface** (⌥⌘1 to ⌥⌘6). **Studio** is the default and primary interface; the other five show the same screens in a different style.

## Update the Mac app

Install a numbered GitHub release once. Lightspeed then checks for a newer release when it starts. You can also choose **Lightspeed Harness → Check for Updates…** at any time. Save unfinished work before choosing **Download and Restart**. Lightspeed verifies the download, replaces the installed app and reopens it without changing your workspace data.

The app must be in a writable folder. If macOS won’t let Lightspeed replace it, move it to an Applications folder you can write to and try again. Local builds and GitHub Actions previews do not receive updates; switch to a numbered release to enable the updater.

## Run from Terminal instead

The steps below are for macOS or Linux users who want the command-line tools. The sample checks the same part on your laptop without starting a server.

### 1. Get the tools

On macOS or Linux, you’ll need access to the Lightspeed Harness repo on GitHub, [Git](https://git-scm.com/install/) to download the code, and [Rust](https://rustup.rs/) to build it. Install Rust with the default stable option. You’ll also need [Python 3](https://www.python.org/downloads/) for the sample to pass IDs between commands; there’s nothing to install with `pip`.

Open a new Terminal window and paste:

```sh
git --version
cargo --version
python3 --version
```

You should see three version numbers. Cargo is the build tool that comes with Rust.

### 2. Download and launch

```sh
git clone --branch main --single-branch https://github.com/mariothapliyal/lightspeed-harness
cd lightspeed-harness
cargo build -p harness-cli --locked
target/debug/lsh --help
```

The first build downloads what it needs and can take a few minutes. Look for `Finished`, then `Lightspeed harness command line` and a list of commands. `lsh` is the harness program. Each command runs and returns you to the prompt. Next time, open Terminal in `lightspeed-harness` and run `target/debug/lsh --help` again; rebuild after updating the code.

### 3. Try a sample part

In the same Terminal, paste this whole block. It loads a 3D model of a plate with a hole, saves it as the first version of a part, and measures it. Each run uses a fresh demo folder in your home directory, separate from your other work.

```sh
(
  set -e
  export LSH_ROOT="$(mktemp -d "$HOME/lsh-demo.XXXXXX")"
  export LSH_TENANT=demo LSH_ACTOR=local
  target/debug/lsh create-part demo-plate "Sample plate"
  file_id=$(target/debug/lsh add-artifact \
    crates/harness-geometry/tests/fixtures/plate_with_hole.step --media-type model/step \
    | python3 -c 'import json, sys; print(json.load(sys.stdin)["artifacts"][0])')
  revision=$(target/debug/lsh create-revision demo-plate --artifact "geometry=$file_id" \
    | python3 -c 'import json, sys; print(json.load(sys.stdin)["metadata"]["revision"])')
  target/debug/lsh inspect-geometry "$revision"
  printf '\nDemo data saved in %s\n' "$LSH_ROOT"
)
```

You should see a text report with `"passed": true` and a hole with a `"diameter_mm"` of `20.0`. The last line tells you where the harness saved the demo data. It hasn’t cut anything; those measurements came from the sample file.

### If you get stuck

- **`cargo: command not found`:** Open a new Terminal after installing Rust and try again.
- **GitHub says “Repository not found” or denies access:** Sign in using a GitHub account that can access the repo, then retry the download.
- **Rust can’t find a linker:** Install Apple’s Command Line Tools with `xcode-select --install` on macOS, or your distribution’s C build tools on Linux.
- **`target/debug/lsh` isn’t found:** Check that you’re in `lightspeed-harness` and that the build printed `Finished`.

## What can’t run yet

The ToolDance X1 isn’t due until March 2027. Until it arrives, you can check files and run software-only trials, but you can’t confirm the X1’s real limits, verify machine instructions (G-code) on its controller, or cut and measure a test part. This demo does not connect to a machine.

Connecting another program instead? See [customer server options](08-customer-agents.md#surfaces).
