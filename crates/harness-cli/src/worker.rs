//! Runs a declared worker as a separate process, in a fixed work area.
//!
//! A worker is declared in a JSON file: its name and version, the command to
//! run, the files that pin it, and its sandbox. The hub writes its request
//! into a fresh directory, runs the command with that directory as its only
//! argument, and reads back what the worker left in `out/`.

use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use harness_core::artifact::MAX_ARTIFACT_BYTES;
use harness_core::assembly::{AssemblyFacts, AssemblyWorker, PlacedPart, TreePart};
use harness_core::design::{DesignWorker, RebuildInput, WorkerId, MAX_OUTPUTS};
use harness_core::{Digest, Error};
use serde::Deserialize;

/// The largest facts or tree file a worker may hand back.
const MAX_REPORT_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Sandbox {
    /// macOS `sandbox-exec`: no network, and writes only inside the work area.
    Macos,
    /// No sandbox. Recorded on everything the worker produces.
    None,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    name: String,
    version: String,
    /// The program and its arguments. The work area is added as the last argument.
    command: Vec<String>,
    /// Files whose contents are part of the worker's version, such as its script.
    #[serde(default)]
    pin: Vec<PathBuf>,
    sandbox: Sandbox,
    timeout_seconds: u64,
}

pub struct ProcessWorker {
    what: &'static str,
    id: WorkerId,
    command: Vec<String>,
    sandbox: Sandbox,
    timeout: Duration,
}

impl ProcessWorker {
    fn bad(&self, reason: impl Into<String>) -> Error {
        Error::invalid(self.what, reason)
    }

    /// Reads a worker declaration. Paths in it are relative to the file.
    pub fn load(what: &'static str, path: &Path) -> Result<Self, Error> {
        let bad = |reason: String| Error::invalid(what, reason);
        let config: Config = serde_json::from_slice(&fs::read(path)?)
            .map_err(|error| bad(format!("its declaration cannot be parsed: {error}")))?;
        if config.command.is_empty()
            || config.name.trim().is_empty()
            || config.version.trim().is_empty()
        {
            return Err(bad(
                "its declaration needs a name, a version and a command".to_owned()
            ));
        }
        if config.timeout_seconds == 0 {
            return Err(bad("its timeout is zero".to_owned()));
        }
        if config.sandbox == Sandbox::Macos && !cfg!(target_os = "macos") {
            return Err(bad(
                "the macos sandbox is declared, but this is not macOS; no other sandbox is built"
                    .to_owned(),
            ));
        }
        let base = path.parent().unwrap_or(Path::new("."));
        let mut pins = String::new();
        for pin in &config.pin {
            let bytes = fs::read(base.join(pin)).map_err(|error| {
                bad(format!(
                    "pinned file {} cannot be read: {error}",
                    pin.display()
                ))
            })?;
            pins.push_str(Digest::of(&bytes).as_str());
        }
        let pinned = Digest::of(pins.as_bytes());
        let version = if config.pin.is_empty() {
            config.version
        } else {
            format!(
                "{}+{}",
                config.version,
                pinned.as_str().get(..12).unwrap_or_default()
            )
        };
        Ok(Self {
            what,
            id: WorkerId {
                name: config.name,
                version,
                sandboxed: config.sandbox != Sandbox::None,
            },
            command: config.command,
            sandbox: config.sandbox,
            timeout: Duration::from_secs(config.timeout_seconds),
        })
    }

    fn command_in(&self, work: &Path) -> Result<Command, Error> {
        let work_text = work
            .to_str()
            .ok_or_else(|| self.bad("the work area path is not UTF-8"))?;
        let mut parts: Vec<String> = Vec::new();
        if self.sandbox == Sandbox::Macos {
            if work_text.contains(['"', '\\']) {
                return Err(self.bad("the work area path cannot be written in a sandbox profile"));
            }
            let profile = format!(
                "(version 1)(allow default)(deny network*)(deny file-write*)\
                 (allow file-write* (subpath \"{work_text}\"))\
                 (allow file-write-data (literal \"/dev/null\") (literal \"/dev/dtracehelper\"))"
            );
            parts.extend(["/usr/bin/sandbox-exec".to_owned(), "-p".to_owned(), profile]);
        }
        parts.extend(self.command.iter().cloned());
        parts.push(work_text.to_owned());
        let (program, arguments) = parts
            .split_first()
            .ok_or_else(|| self.bad("it has no command"))?;
        let mut command = Command::new(program);
        let scratch = work.join("tmp");
        command
            .args(arguments)
            .current_dir(work)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", &scratch)
            .env("TMPDIR", &scratch)
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(fs::File::create(work.join("stderr.txt"))?);
        Ok(command)
    }

    /// Runs the worker once: `prepare` fills the work area, the command
    /// runs, and `collect` reads what it left. The work area is then removed.
    fn run<T>(
        &self,
        failed: &'static str,
        prepare: impl FnOnce(&Path) -> Result<(), Error>,
        collect: impl FnOnce(&Path) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0);
        let area = std::env::temp_dir().join(format!("lsh-worker-{}-{stamp}", std::process::id()));
        fs::create_dir_all(&area)?;
        // The sandbox profile names the real path, not a link to it.
        let work = fs::canonicalize(&area)?;
        let result = (|| {
            for folder in ["out", "tmp"] {
                fs::create_dir_all(work.join(folder))?;
            }
            prepare(&work)?;
            let mut child = self
                .command_in(&work)?
                .spawn()
                .map_err(|error| self.bad(format!("its command could not be started: {error}")))?;
            let deadline = Instant::now() + self.timeout;
            let status = loop {
                if let Some(status) = child.try_wait()? {
                    break status;
                }
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(self.bad(format!(
                        "it did not finish within {} seconds and was stopped",
                        self.timeout.as_secs()
                    )));
                }
                std::thread::sleep(Duration::from_millis(20));
            };
            if !status.success() {
                let mut said = String::new();
                let _ = fs::File::open(work.join("stderr.txt"))
                    .map(|file| file.take(4096).read_to_string(&mut said));
                let last = said
                    .lines()
                    .rev()
                    .find(|line| !line.trim().is_empty())
                    .unwrap_or("it said nothing");
                return Err(Error::invalid(
                    failed,
                    format!("the worker failed ({status}): {last}"),
                ));
            }
            collect(&work)
        })();
        let _ = fs::remove_dir_all(&work);
        result
    }

    fn read_report<T: serde::de::DeserializeOwned>(&self, path: &Path) -> Result<T, Error> {
        if fs::metadata(path).map(|meta| meta.len()).unwrap_or(0) > MAX_REPORT_BYTES {
            return Err(self.bad("its report is too large"));
        }
        let bytes = fs::read(path).map_err(|_| self.bad("it left no report"))?;
        serde_json::from_slice(&bytes)
            .map_err(|error| self.bad(format!("its report cannot be parsed: {error}")))
    }

    fn read_step(&self, path: &Path) -> Result<Vec<u8>, Error> {
        if fs::metadata(path)?.len() > MAX_ARTIFACT_BYTES {
            return Err(self.bad(format!(
                "an output is larger than {MAX_ARTIFACT_BYTES} bytes"
            )));
        }
        Ok(fs::read(path)?)
    }
}

impl DesignWorker for ProcessWorker {
    fn id(&self) -> WorkerId {
        self.id.clone()
    }

    fn rebuild(&self, input: &RebuildInput<'_>) -> Result<BTreeMap<String, Vec<u8>>, Error> {
        self.run(
            "design source",
            |work| {
                for (path, bytes) in input.files {
                    let target = work.join("source").join(path);
                    if let Some(parent) = target.parent() {
                        fs::create_dir_all(parent)?;
                    }
                    fs::write(target, bytes)?;
                }
                let request =
                    serde_json::json!({ "entry": input.entry, "parameters": input.parameters });
                Ok(fs::write(
                    work.join("request.json"),
                    serde_json::to_vec(&request)?,
                )?)
            },
            |work| {
                let mut outputs = BTreeMap::new();
                for entry in fs::read_dir(work.join("out"))? {
                    let path = entry?.path();
                    let name = path.file_stem().and_then(|stem| stem.to_str());
                    let is_step = path
                        .extension()
                        .is_some_and(|extension| extension == "step");
                    let (Some(name), true) = (name, is_step) else {
                        continue;
                    };
                    if outputs.len() >= MAX_OUTPUTS {
                        return Err(
                            self.bad(format!("it produced more than {MAX_OUTPUTS} outputs"))
                        );
                    }
                    outputs.insert(name.to_owned(), self.read_step(&path)?);
                }
                Ok(outputs)
            },
        )
    }
}

#[derive(Deserialize)]
struct TreeFile {
    parts: Vec<TreeEntry>,
}

#[derive(Deserialize)]
struct TreeEntry {
    file: String,
    name: String,
    placements: Vec<[[f64; 4]; 3]>,
}

impl AssemblyWorker for ProcessWorker {
    fn id(&self) -> WorkerId {
        self.id.clone()
    }

    fn facts(&self, parts: &[PlacedPart<'_>]) -> Result<AssemblyFacts, Error> {
        self.run(
            "assembly",
            |work| {
                fs::create_dir_all(work.join("parts"))?;
                let mut listed = Vec::new();
                for (index, part) in parts.iter().enumerate() {
                    let file = format!("parts/{index}.step");
                    fs::write(work.join(&file), part.step)?;
                    listed.push(serde_json::json!({ "file": file, "placements": part.placements }));
                }
                let request = serde_json::json!({ "mode": "facts", "parts": listed });
                Ok(fs::write(
                    work.join("request.json"),
                    serde_json::to_vec(&request)?,
                )?)
            },
            |work| self.read_report(&work.join("out").join("facts.json")),
        )
    }

    fn read_assembly(&self, step: &[u8]) -> Result<Vec<TreePart>, Error> {
        self.run(
            "STEP assembly",
            |work| {
                fs::write(work.join("assembly.step"), step)?;
                let request = serde_json::json!({ "mode": "read", "file": "assembly.step" });
                Ok(fs::write(
                    work.join("request.json"),
                    serde_json::to_vec(&request)?,
                )?)
            },
            |work| {
                let tree: TreeFile = self.read_report(&work.join("out").join("tree.json"))?;
                let mut parts = Vec::new();
                for entry in tree.parts {
                    let plain = !entry.file.is_empty()
                        && entry
                            .file
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
                    if !plain {
                        return Err(self.bad("its tree names a file outside its output folder"));
                    }
                    parts.push(TreePart {
                        name: entry.name,
                        step: self.read_step(&work.join("out").join(&entry.file))?,
                        placements: entry.placements,
                    });
                }
                Ok(parts)
            },
        )
    }
}
