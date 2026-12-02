//! Runs a design worker as a separate process, in a fixed work area.
//!
//! The worker is declared in a JSON file: its name and version, the command
//! to run, the files that pin it, and its sandbox. The hub writes the
//! submitted source into a fresh directory, runs the command with that
//! directory as its only argument, and reads back the STEP files it left in
//! `out/`.

use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use harness_core::artifact::MAX_ARTIFACT_BYTES;
use harness_core::design::{DesignWorker, RebuildInput, WorkerId, MAX_OUTPUTS};
use harness_core::{Digest, Error};
use serde::Deserialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Sandbox {
    /// macOS `sandbox-exec`: no network, and writes only inside the work area.
    Macos,
    /// No sandbox. Recorded on every submission.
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

pub struct ProcessDesignWorker {
    id: WorkerId,
    command: Vec<String>,
    sandbox: Sandbox,
    timeout: Duration,
}

fn bad(reason: impl Into<String>) -> Error {
    Error::invalid("design worker", reason)
}

impl ProcessDesignWorker {
    /// Reads a worker declaration. Paths in it are relative to the file.
    pub fn load(path: &Path) -> Result<Self, Error> {
        let config: Config = serde_json::from_slice(&fs::read(path)?)
            .map_err(|error| bad(format!("its declaration cannot be parsed: {error}")))?;
        if config.command.is_empty()
            || config.name.trim().is_empty()
            || config.version.trim().is_empty()
        {
            return Err(bad("its declaration needs a name, a version and a command"));
        }
        if config.timeout_seconds == 0 {
            return Err(bad("its timeout is zero"));
        }
        if config.sandbox == Sandbox::Macos && !cfg!(target_os = "macos") {
            return Err(bad(
                "the macos sandbox is declared, but this is not macOS; no other sandbox is built",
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
            .ok_or_else(|| bad("the work area path is not UTF-8"))?;
        let mut parts: Vec<String> = Vec::new();
        if self.sandbox == Sandbox::Macos {
            if work_text.contains(['"', '\\']) {
                return Err(bad(
                    "the work area path cannot be written in a sandbox profile",
                ));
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
            .ok_or_else(|| bad("it has no command"))?;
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

    fn run(
        &self,
        work: &Path,
        input: &RebuildInput<'_>,
    ) -> Result<BTreeMap<String, Vec<u8>>, Error> {
        for (path, bytes) in input.files {
            let target = work.join("source").join(path);
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(target, bytes)?;
        }
        for folder in ["out", "tmp"] {
            fs::create_dir_all(work.join(folder))?;
        }
        let request = serde_json::json!({ "entry": input.entry, "parameters": input.parameters });
        fs::write(work.join("request.json"), serde_json::to_vec(&request)?)?;

        let mut child = self
            .command_in(work)?
            .spawn()
            .map_err(|error| bad(format!("its command could not be started: {error}")))?;
        let deadline = Instant::now() + self.timeout;
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                return Err(bad(format!(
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
                "design source",
                format!("the worker could not rebuild it ({status}): {last}"),
            ));
        }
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
                return Err(bad(format!("it produced more than {MAX_OUTPUTS} outputs")));
            }
            if fs::metadata(&path)?.len() > MAX_ARTIFACT_BYTES {
                return Err(bad(format!(
                    "its output {name} is larger than {MAX_ARTIFACT_BYTES} bytes"
                )));
            }
            outputs.insert(name.to_owned(), fs::read(&path)?);
        }
        Ok(outputs)
    }
}

impl DesignWorker for ProcessDesignWorker {
    fn id(&self) -> WorkerId {
        self.id.clone()
    }

    fn rebuild(&self, input: &RebuildInput<'_>) -> Result<BTreeMap<String, Vec<u8>>, Error> {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0);
        let area = std::env::temp_dir().join(format!("lsh-design-{}-{stamp}", std::process::id()));
        fs::create_dir_all(&area)?;
        // The sandbox profile names the real path, not a link to it.
        let work = fs::canonicalize(&area)?;
        let result = self.run(&work, input);
        let _ = fs::remove_dir_all(&work);
        result
    }
}
