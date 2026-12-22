//! Runs a declared worker as a separate process, in a fixed work area.
//!
//! A worker is declared in a JSON file: its name and version, the command to
//! run, the files that pin it, and its sandbox. The hub writes its request
//! into a fresh directory, runs the command with that directory as its only
//! argument, and reads back what the worker left in `out/`.

use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use harness_core::artifact::MAX_ARTIFACT_BYTES;
use harness_core::assembly::{AssemblyFacts, AssemblyWorker, PlacedPart, TreePart};
use harness_core::design::{check_source_path, DesignWorker, RebuildInput, WorkerId, MAX_OUTPUTS};
use harness_core::product::MAX_LINES;
use harness_core::{Digest, Error};
use serde::Deserialize;

/// The largest facts or tree file a worker may hand back.
const MAX_REPORT_BYTES: u64 = 32 * 1024 * 1024;

/// How far a worker's work area may grow beyond what `lsh` put in it, in
/// bytes and in entries, before `lsh` stops the worker: 1 GiB and 100 000.
const AREA_GROWTH: (u64, u64) = (1024 * 1024 * 1024, 100_000);

/// How often `lsh` measures the work area while the worker runs.
const AREA_CHECK: Duration = Duration::from_millis(250);

/// The file-size limit the worker runs under, in the blocks `/bin/sh`'s
/// `ulimit -f` counts: 1024 bytes on macOS (128 MiB and 2 KiB), 512 where
/// the shell counts as POSIX says (64 MiB and 1 KiB). Either way a file cut
/// short at the limit is larger than any output or report `lsh` takes, so
/// it is refused, never read as complete. Set in `START`.
const FILE_BLOCKS: u64 = 131_074;
const _: () =
    assert!(FILE_BLOCKS * 512 > MAX_ARTIFACT_BYTES && FILE_BLOCKS * 512 > MAX_REPORT_BYTES);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Sandbox {
    /// macOS `sandbox-exec`: everything is denied except what the profile
    /// below allows: no network, writes only inside the work area, reads
    /// only of the work area, the interpreter's own install, the files that
    /// pin the worker, the folders it declares, and the system's libraries,
    /// and only its own program and a few named system tools may run.
    Macos,
    /// The Linux sandbox (`crate::sandbox_linux`): Landlock lets the worker
    /// write only inside its work area, read only what the macOS profile
    /// lets it read (with the Linux system folders in place of the macOS
    /// ones) and run only the same programs; a seccomp filter takes away its
    /// sockets, so it has no network.
    Linux,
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
    /// Further files or folders the sandboxed worker may read, such as data
    /// it ships with. Never the work area's parent, `/` or the home folder.
    #[serde(default)]
    read: Vec<PathBuf>,
    sandbox: Sandbox,
    timeout_seconds: u64,
}

pub struct ProcessWorker {
    what: &'static str,
    /// The worker as recorded. Its version is set again before each run.
    id: Mutex<WorkerId>,
    /// The version as declared, before any hash is added.
    declared: String,
    command: Vec<String>,
    sandbox: Sandbox,
    /// What the sandbox lets the worker read beyond the system's own folders.
    reads: Reads,
    timeout: Duration,
    /// How far the work area may grow, in bytes and entries (`AREA_GROWTH`).
    area_growth: (u64, u64),
    /// The pinned files and the digest of their contents when loaded. They
    /// are hashed again before each run, so that a long-running server never
    /// records the old version for a changed script.
    pins: Vec<PathBuf>,
    pinned: Digest,
    /// Files whose contents go into the version on each run, with the pins:
    /// the program unless it is a system program, and every file the command
    /// names by its full path.
    ///
    /// The version still does not describe: the interpreter a script runs
    /// under when it is a system program, the libraries the program loads
    /// (build123d and its kernel), code given inline (`-c "..."`), a module
    /// named with `-m`, a file named inside an argument (`--script=/x.py`) or
    /// by a relative path, a program found on the path, and any file that
    /// changes between the hash and the start of the run.
    hashed: Vec<PathBuf>,
}

/// Folders whose programs belong to the system, not to a worker.
const SYSTEM_PROGRAMS: [&str; 6] = [
    "/bin",
    "/sbin",
    "/usr/bin",
    "/usr/sbin",
    "/usr/libexec",
    "/System",
];

/// The digests of the files' contents, in order, as one text.
fn file_digests(files: &[PathBuf], what: &'static str) -> Result<String, Error> {
    let mut digests = String::new();
    for pin in files {
        let bytes = fs::read(pin).map_err(|error| {
            Error::invalid(
                what,
                format!(
                    "the file {} it pins or names cannot be read: {error}",
                    pin.display()
                ),
            )
        })?;
        digests.push_str(Digest::of(&bytes).as_str());
    }
    Ok(digests)
}

/// The files the command names by their full path (its script, say).
fn named_files(arguments: &[String]) -> impl Iterator<Item = PathBuf> + '_ {
    arguments
        .iter()
        .map(PathBuf::from)
        .filter(|path| path.is_absolute() && path.is_file())
}

/// The real paths (links resolved) the sandbox lets a worker read or run.
#[derive(Default)]
struct Reads {
    /// The programs it may run, by literal path: its program as named and
    /// resolved, and what that program starts in turn.
    programs: Vec<PathBuf>,
    /// The interpreter's install, read with everything under it.
    installs: Vec<PathBuf>,
    /// Folders the declaration lists under `read`, with everything under them.
    folders: Vec<PathBuf>,
    /// Single files or folder listings.
    files: Vec<PathBuf>,
}

/// System folders every sandboxed worker may read: the system's libraries
/// and frameworks, its shared library cache, and the shell's tools. Nothing
/// here holds user data.
const SYSTEM_FOLDERS: [&str; 5] = [
    "/System/Library",
    "/System/Cryptexes",
    "/System/Volumes/Preboot/Cryptexes",
    "/usr/lib",
    "/bin",
];

/// The system programs a sandboxed worker may run, beyond its own program.
/// Only these: the rest of `/bin` (`launchctl` among them) stays shut. On a
/// Linux system whose core tools are one program under many names (Ubuntu
/// 26.04), allowing `cat` allows the others too, such as `id`: they are the
/// same file, and no less confined.
const SYSTEM_RUNNABLE: [&str; 7] = [
    // The shell a script worker runs under.
    "/bin/sh",
    // The repo's test workers copy a fixture into `out`.
    "/bin/cp",
    // The read test tries to read the hub's log.
    "/bin/cat",
    // The read test tries to list the hub's folder.
    "/bin/ls",
    // The test of a process left running swaps an output for a link and back.
    "/bin/rm",
    "/bin/ln",
    // The same test waits for that process to start.
    "/bin/sleep",
];

/// Single system paths a worker reads. The interpreter aborts at start-up
/// unless it may open `/` itself (a listing of the top-level folder names);
/// `/bin/sh` reads `/private/var/select/sh` to choose its shell.
const SYSTEM_FILES: [&str; 5] = [
    "/",
    "/dev/null",
    "/dev/random",
    "/dev/urandom",
    "/private/var/select/sh",
];

/// The top-level links to `/private`, followed on the way to a temporary
/// folder (`/var/folders/..`) or a file under `/tmp`.
const SYSTEM_LINKS: [&str; 3] = ["/var", "/tmp", "/etc"];

/// System folders a worker in the Linux sandbox may read: the system's
/// libraries (with an interpreter's standard library and packages kept under
/// `/usr/lib`), the time zones, and what the kernel says about the
/// processors. Not `/proc`: through it a worker could read the environment
/// of `lsh` and of every other process of the same user (seen on Linux 6.18,
/// where Landlock refused tracing them but not that read).
#[cfg(target_os = "linux")]
const LINUX_FOLDERS: [&str; 8] = [
    "/lib",
    "/lib32",
    "/lib64",
    "/usr/lib",
    "/usr/lib32",
    "/usr/lib64",
    "/usr/share/zoneinfo",
    "/sys/devices/system/cpu",
];

/// Single system files a worker in the Linux sandbox may read: what the
/// program loader, the time and the user's name need, and the random and
/// zero devices. `/dev/null` may be written too. The rest of `/etc` is shut,
/// except its `python*` folders.
#[cfg(target_os = "linux")]
const LINUX_FILES: [&str; 9] = [
    "/etc/ld.so.cache",
    "/etc/ld.so.preload",
    "/etc/localtime",
    "/etc/passwd",
    "/etc/group",
    "/etc/nsswitch.conf",
    "/dev/random",
    "/dev/urandom",
    "/dev/zero",
];

/// True when reading everything under `path` would open far more than one
/// worker's own files: `/`, `/usr`, the home folder or any folder above it,
/// or the temporary folder (which holds other work areas) or any above it.
fn too_wide(path: &Path) -> bool {
    let above = |other: Option<PathBuf>| {
        other
            .and_then(|other| fs::canonicalize(other).ok())
            .is_some_and(|other| other.starts_with(path))
    };
    path.parent().is_none()
        || path == Path::new("/usr")
        || above(std::env::var_os("HOME").map(PathBuf::from))
        || above(Some(std::env::temp_dir()))
}

/// Why opening all of an install would open more than the interpreter: it is
/// a folder straight under the home folder (`~/.local`, `~/.cargo`), a shared
/// tool prefix, or it holds settings or data (`etc`, `var`).
fn install_holds_more(install: &Path) -> Option<String> {
    let home = std::env::var_os("HOME").and_then(|home| fs::canonicalize(home).ok());
    if home.is_some_and(|home| install.parent() == Some(home.as_path())) {
        return Some("it is a folder straight under the home folder".to_owned());
    }
    if install == Path::new("/usr/local") || install == Path::new("/opt/homebrew") {
        return Some("it is a shared tool folder".to_owned());
    }
    ["var", "etc"]
        .iter()
        .find(|name| install.join(name).is_dir())
        .map(|name| format!("it holds a folder named {name}"))
}

/// The folder above `bin`, if the program sits in a `bin` folder.
fn above_bin(program: &Path) -> Option<&Path> {
    let folder = program.parent()?;
    folder
        .file_name()
        .is_some_and(|name| name == "bin")
        .then(|| folder.parent())
        .flatten()
}

impl Reads {
    /// Works out what a sandboxed worker may read and run from its declaration.
    /// `pins` are the pinned files and `files_named` the files the command names.
    fn of(
        config: &Config,
        base: &Path,
        pins: &[PathBuf],
        files_named: &[PathBuf],
        what: &'static str,
    ) -> Result<Self, Error> {
        let bad = |reason: String| Error::invalid(what, reason);
        let real = |path: &Path| {
            fs::canonicalize(path)
                .map_err(|error| bad(format!("{} cannot be found: {error}", path.display())))
        };
        let mut reads = Self::default();
        let program = config
            .command
            .first()
            .ok_or_else(|| bad("its declaration needs a command".to_owned()))?;
        let program = Path::new(program);
        if !program.is_absolute() {
            return Err(bad(
                "a sandboxed worker's program must be named by its full path".to_owned(),
            ));
        }
        for path in &config.read {
            let path = real(&base.join(path))?;
            if too_wide(&path) {
                return Err(bad(format!(
                    "it declares that it reads {}, which would open far more than its own files",
                    path.display()
                )));
            }
            reads.folders.push(path);
        }
        // The program as named (in a virtual environment, a link in its
        // `bin`) and the program it resolves to: both may run.
        let resolved = real(program)?;
        let named = program
            .parent()
            .map(real)
            .transpose()?
            .zip(program.file_name())
            .map(|(folder, name)| folder.join(name))
            .unwrap_or_else(|| resolved.clone());
        // Its install: the folder above the resolved program's `bin` (an
        // interpreter's own install), and the folder above the named
        // program's `bin` only when it is a virtual environment. A program
        // outside a `bin` folder, or a system program, gets no install: the
        // program file alone is readable.
        let mut installs: Vec<PathBuf> = above_bin(&resolved)
            .map(Path::to_path_buf)
            .into_iter()
            .collect();
        if let Some(venv) = above_bin(&named).filter(|venv| venv.join("pyvenv.cfg").is_file()) {
            installs.push(venv.to_path_buf());
        }
        for install in installs {
            let covered = reads
                .folders
                .iter()
                .any(|folder| install.starts_with(folder));
            if too_wide(&install) || covered || reads.installs.contains(&install) {
                continue;
            }
            if let Some(why) = install_holds_more(&install) {
                return Err(bad(format!(
                    "its program's install {} would open more than the interpreter ({why}); to open it, list the install folder {} itself, or a folder above it, under \"read\" (a folder inside it is not enough)",
                    install.display(),
                    install.display()
                )));
            }
            reads.installs.push(install);
        }
        reads.programs.extend([named, resolved.clone()]);
        // A macOS framework Python starts its app bundle's copy of itself.
        if let Some(install) = above_bin(&resolved) {
            let app = install.join("Resources/Python.app/Contents/MacOS/Python");
            if app.is_file() {
                reads.programs.push(app);
            }
        }
        // `/bin/sh` starts the shell `/private/var/select/sh` names.
        if let Ok(shell) = fs::canonicalize("/private/var/select/sh") {
            reads.programs.push(shell);
        }
        reads
            .programs
            .extend(SYSTEM_RUNNABLE.iter().map(PathBuf::from));
        // The kernel runs each program's loader with it, so the loader must
        // be runnable too.
        #[cfg(target_os = "linux")]
        {
            let loaders: Vec<PathBuf> = reads
                .programs
                .iter()
                .filter_map(|program| crate::sandbox_linux::interpreter(program))
                .collect();
            reads.programs.extend(loaders);
        }
        reads.programs.sort();
        reads.programs.dedup();
        // Files the command names (its script) and the files that pin the
        // worker, with a listing of their folders so imports can be found.
        for file in files_named.iter().chain(pins) {
            let file = real(file)?;
            if let Some(folder) = file.parent() {
                reads.files.push(folder.to_path_buf());
            }
            reads.files.push(file);
        }
        // The worker may launch an executable explicitly named in its command,
        // such as the pinned SolidCraft binary.
        #[cfg(unix)]
        for file in files_named {
            use std::os::unix::fs::PermissionsExt;
            let resolved = real(file)?;
            if fs::metadata(&resolved)?.permissions().mode() & 0o111 != 0 {
                reads.programs.extend([file.clone(), resolved]);
            }
        }
        reads.files.sort();
        reads.files.dedup();
        Ok(reads)
    }

    /// What the Linux sandbox lets the worker do with each path: the same as
    /// the macOS profile, with the Linux system folders. Paths the system
    /// does not have are left out when it is applied.
    #[cfg(target_os = "linux")]
    fn linux_grants(&self, work: &Path) -> Vec<(PathBuf, crate::sandbox_linux::Grant)> {
        use crate::sandbox_linux::Grant;
        let mut grants: Vec<(PathBuf, Grant)> = LINUX_FOLDERS
            .iter()
            .chain(&LINUX_FILES)
            .map(|path| (PathBuf::from(path), Grant::Read))
            .collect();
        grants.push((PathBuf::from("/dev/null"), Grant::Null));
        // The interpreter's settings, as Debian keeps them (`/etc/python3.12`).
        if let Ok(listing) = fs::read_dir("/etc") {
            grants.extend(
                listing
                    .flatten()
                    .filter(|entry| entry.file_name().to_string_lossy().starts_with("python"))
                    .map(|entry| (entry.path(), Grant::Read)),
            );
        }
        for folder in self.installs.iter().chain(&self.folders) {
            grants.push((folder.clone(), Grant::Read));
        }
        // A pinned or named file is read; its folder is listed, not read.
        for file in &self.files {
            let grant = if file.is_dir() {
                Grant::List
            } else {
                Grant::Read
            };
            grants.push((file.clone(), grant));
        }
        for program in &self.programs {
            grants.push((program.clone(), Grant::Run));
        }
        grants.push((work.to_path_buf(), Grant::Work));
        grants
    }

    /// The sandbox profile: deny everything, then allow what is listed.
    fn profile(&self, work: &Path, what: &'static str) -> Result<String, Error> {
        let quote = |path: &Path| -> Result<String, Error> {
            match path.to_str() {
                Some(text) if !text.contains(['"', '\\']) => Ok(format!("\"{text}\"")),
                _ => Err(Error::invalid(
                    what,
                    format!(
                        "the path {} cannot be written in a sandbox profile",
                        path.display()
                    ),
                )),
            }
        };
        let rule = |kind: &str, paths: &[&Path]| -> Result<String, Error> {
            let mut text = String::new();
            for path in paths {
                text.push_str(&format!(" ({kind} {})", quote(path)?));
            }
            Ok(text)
        };
        let runnable: Vec<&Path> = self.programs.iter().map(PathBuf::as_path).collect();
        let mut files: Vec<&Path> = SYSTEM_FILES.iter().map(Path::new).collect();
        files.extend(self.files.iter().map(PathBuf::as_path));
        files.extend(&runnable);
        let readable: Vec<&Path> = SYSTEM_FOLDERS
            .iter()
            .map(Path::new)
            .chain(self.installs.iter().map(PathBuf::as_path))
            .chain(self.folders.iter().map(PathBuf::as_path))
            .collect();
        // Every folder above a readable path may be looked at (not listed),
        // because the interpreter checks each step of a path it opens.
        let mut above: Vec<&Path> = SYSTEM_LINKS.iter().map(Path::new).collect();
        for path in readable.iter().chain(&files).chain([&work]) {
            above.extend(path.ancestors().skip(1));
        }
        above.sort();
        above.dedup();
        // The deny comes after the allow, so it wins for `work` itself: the
        // worker writes inside its work folder but cannot remove, rename or
        // change the mode of the folder, nor put a link in its place for
        // `lsh` to follow when it takes `out`.
        Ok(format!(
            "(version 1)(deny default)\
             (allow process-fork)\
             (allow process-exec{exec})\
             (allow file-read*{read}{work_rule}{files})\
             (allow file-map-executable{read}{exec})\
             (allow file-read-metadata{above})\
             (allow file-write*{work_rule})\
             (deny file-write*{work_itself})\
             (allow file-write-data (literal \"/dev/null\"))\
             (allow sysctl-read)",
            exec = rule("literal", &runnable)?,
            read = rule("subpath", &readable)?,
            work_rule = rule("subpath", &[work])?,
            work_itself = rule("literal", &[work])?,
            files = rule("literal", &files)?,
            above = rule("literal", &above)?,
        ))
    }
}

impl ProcessWorker {
    fn bad(&self, reason: impl Into<String>) -> Error {
        Error::invalid(self.what, reason)
    }

    /// Reads a worker declaration. Paths in it are relative to the file.
    pub fn load(what: &'static str, path: &Path) -> Result<Self, Error> {
        let bad = |reason: String| Error::invalid(what, reason);
        let text = fs::read(path).map_err(|error| {
            bad(format!(
                "its declaration {} cannot be read: {error}",
                path.display()
            ))
        })?;
        let config: Config = serde_json::from_slice(&text)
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
                "the macos sandbox is declared, but this is not macOS; declare the sandbox this system has (\"linux\" on Linux)"
                    .to_owned(),
            ));
        }
        if config.sandbox == Sandbox::Linux {
            #[cfg(target_os = "linux")]
            crate::sandbox_linux::check()
                .map_err(|why| bad(format!("the linux sandbox cannot be applied here: {why}")))?;
            #[cfg(not(target_os = "linux"))]
            return Err(bad(
                "the linux sandbox is declared, but this is not Linux; declare the sandbox this system has (\"macos\" on macOS)"
                    .to_owned(),
            ));
        }
        let base = path.parent().unwrap_or(Path::new("."));
        let pins: Vec<PathBuf> = config.pin.iter().map(|pin| base.join(pin)).collect();
        let named: Vec<PathBuf> =
            named_files(config.command.get(1..).unwrap_or_default()).collect();
        let reads = if config.sandbox != Sandbox::None {
            Reads::of(&config, base, &pins, &named, what)?
        } else {
            Reads::default()
        };
        let pins_text = file_digests(&pins, what)?;
        let pinned = Digest::of(pins_text.as_bytes());
        // The program (a relative one is found on the path and not hashed)
        // and every file the command names go into the version on each run.
        let program = config
            .command
            .iter()
            .take(1)
            .map(PathBuf::from)
            .filter(|program| {
                program.is_absolute()
                    && !SYSTEM_PROGRAMS
                        .iter()
                        .any(|system| program.starts_with(system))
            });
        let hashed: Vec<PathBuf> = program.chain(named).collect();
        let mut worker = Self {
            what,
            id: Mutex::new(WorkerId {
                name: config.name,
                version: String::new(),
                sandboxed: config.sandbox != Sandbox::None,
            }),
            declared: config.version,
            command: config.command,
            sandbox: config.sandbox,
            reads,
            timeout: Duration::from_secs(config.timeout_seconds),
            area_growth: AREA_GROWTH,
            pins,
            pinned,
            hashed,
        };
        let version = worker.version(&pins_text)?;
        if let Ok(id) = worker.id.get_mut() {
            id.version = version;
        }
        Ok(worker)
    }

    /// The declared version, plus a hash of the pinned and named files as
    /// they are now, given the pins' digests as just read.
    fn version(&self, pins_text: &str) -> Result<String, Error> {
        if self.pins.is_empty() && self.hashed.is_empty() {
            return Ok(self.declared.clone());
        }
        let mut text = pins_text.to_owned();
        text.push_str(&file_digests(&self.hashed, self.what)?);
        Ok(format!(
            "{}+{}",
            self.declared,
            Digest::of(text.as_bytes()).short()
        ))
    }

    /// The worker as recorded, even if a run panicked while holding it.
    fn recorded(&self) -> std::sync::MutexGuard<'_, WorkerId> {
        self.id
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The worker as recorded for its latest run.
    fn current(&self) -> WorkerId {
        self.recorded().clone()
    }

    /// The command to run, and `lsh`'s own handle to the worker's stderr file.
    fn command_in(&self, work: &Path) -> Result<(Command, fs::File), Error> {
        let work_text = work
            .to_str()
            .ok_or_else(|| self.bad("the work area path is not UTF-8"))?;
        let mut parts: Vec<String> = Vec::new();
        // The worker's program starts only once `lsh` has told the sentinel
        // its group (see `START`); until then a shell waits on a pipe.
        if cfg!(unix) {
            let start = match self.what {
                "design worker" => DESIGN_START,
                _ => START,
            };
            parts.extend(["/bin/sh", "-c", start, "lsh-worker-start"].map(str::to_owned));
        }
        if self.sandbox == Sandbox::Macos {
            let profile = self.reads.profile(work, self.what)?;
            parts.extend(["/usr/bin/sandbox-exec".to_owned(), "-p".to_owned(), profile]);
        }
        parts.extend(self.command.iter().cloned());
        parts.push(work_text.to_owned());
        let (program, arguments) = parts
            .split_first()
            .ok_or_else(|| self.bad("it has no command"))?;
        let mut command = Command::new(program);
        let scratch = work.join("tmp");
        // `lsh` keeps a handle to the file it gives the worker as stderr and
        // reads the reason from that handle, never from the path: the worker
        // may replace `stderr.txt` with a link or a pipe.
        let stderr = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(work.join("stderr.txt"))?;
        command
            .args(arguments)
            .current_dir(work)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("LANG", "C")
            .env("HOME", &scratch)
            .env("TMPDIR", &scratch)
            .env("XDG_CONFIG_HOME", &scratch)
            .env("XDG_CACHE_HOME", &scratch)
            .env("XDG_DATA_HOME", &scratch)
            .env("XDG_RUNTIME_DIR", &scratch)
            .env("PYTHONNOUSERSITE", "1")
            .env("PYTHONDONTWRITEBYTECODE", "1")
            // The same string hashes give the same set order on every run,
            // so a rebuild writes the same bytes.
            .env("PYTHONHASHSEED", "0")
            .stdin(if cfg!(unix) {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::null())
            .stderr(stderr.try_clone()?);
        // The worker leads a process group of its own, so that it can be
        // stopped with everything it starts.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        Ok((command, stderr))
    }

    /// Starts the command, in the Linux sandbox when it is declared.
    fn spawn(&self, command: Command, work: &Path) -> Result<Child, Error> {
        #[cfg(target_os = "linux")]
        if self.sandbox == Sandbox::Linux {
            return crate::sandbox_linux::spawn(command, &self.reads.linux_grants(work)).map_err(
                |why| {
                    self.bad(format!(
                        "its command could not be started in the linux sandbox: {why}"
                    ))
                },
            );
        }
        let _ = work;
        let mut command = command;
        command
            .spawn()
            .map_err(|error| self.bad(format!("its command could not be started: {error}")))
    }

    /// Runs the worker once: `prepare` fills the work area, the command
    /// runs, and `collect` reads what it left in `out` (given the folder `out`
    /// was moved to). The work area is then removed.
    fn run<T>(
        &self,
        failed: &'static str,
        prepare: impl FnOnce(&Path) -> Result<(), Error>,
        collect: impl FnOnce(&Path) -> Result<T, Error>,
    ) -> Result<T, Error> {
        let pins_text = file_digests(&self.pins, self.what)?;
        if Digest::of(pins_text.as_bytes()) != self.pinned {
            return Err(self.bad(
                "a pinned file changed after the worker was loaded; start lsh again so that records carry the new version",
            ));
        }
        // The version recorded for this run describes the files as they are
        // now. (Two runs at once, under `serve-http`, share one record of it.)
        let version = self.version(&pins_text)?;
        self.recorded().version = version;
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0);
        // Two runs in one process can read the same clock value, so each
        // also takes its own number: the names never collide.
        static RUNS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let run = RUNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let area =
            std::env::temp_dir().join(format!("lsh-worker-{}-{stamp}-{run}", std::process::id()));
        // A fresh folder only this user can open: one that is already there
        // (made by someone else on a shared temporary folder) is refused.
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder.create(&area)?;
        // The sandbox profile names the real path, not a link to it.
        let area = fs::canonicalize(&area)?;
        // The worker writes only in `work`. `held` sits beside it, where the
        // profile gives the worker no write access: `out` is moved there
        // before anything in it is read.
        let work = area.join("work");
        let held = area.join("held");
        let mut sentinel = match Sentinel::start(&area) {
            Ok(sentinel) => sentinel,
            Err(error) => {
                let _ = fs::remove_dir_all(&area);
                return Err(self.bad(format!(
                    "the process that cleans up after it could not be started: {error}"
                )));
            }
        };
        let result = (|| {
            for folder in [&work, &held] {
                builder.create(folder)?;
            }
            // The work folder as made. Before `out` is taken, `work` must
            // still be this folder, not a link or another folder put in its
            // place: the move would follow a link and take a folder from
            // elsewhere into the area, which is then removed.
            let made = folder_identity(&work)?;
            for folder in ["out", "tmp"] {
                fs::create_dir_all(work.join(folder))?;
            }
            prepare(&work)?;
            // What `lsh` put in the area; the worker may add `area_growth`.
            let (bytes, entries) = area_size(&work, (u64::MAX, u64::MAX)).map_err(|folder| {
                self.bad(format!("its work area {} cannot be read", folder.display()))
            })?;
            let most = (
                bytes.saturating_add(self.area_growth.0),
                entries.saturating_add(self.area_growth.1),
            );
            let (command, mut stderr) = self.command_in(&work)?;
            let deadline = Instant::now().checked_add(self.timeout).ok_or_else(|| {
                self.bad("its timeout is too long; give timeout_seconds a number of seconds the clock can count, such as 600")
            })?;
            let mut child = self.spawn(command, &work)?;
            sentinel.watch(&child);
            // The sentinel knows the group: the program may start.
            if let Some(mut gate) = child.stdin.take() {
                let _ = gate.write_all(b"go\n");
            }
            // A quick worker is seen soon: the wait starts at 1 ms and
            // doubles up to 20 ms.
            let mut pause = Duration::from_millis(1);
            let mut measured = Instant::now();
            let status = loop {
                match child.try_wait() {
                    Ok(Some(status)) => break status,
                    Ok(None) => {}
                    Err(error) => {
                        stop_group(&mut child);
                        let _ = child.wait();
                        return Err(self.bad(format!(
                            "it could not be waited on and was stopped: {error}"
                        )));
                    }
                }
                if Instant::now() >= deadline {
                    stop_group(&mut child);
                    let _ = child.wait();
                    return Err(self.bad(format!(
                        "it did not finish within {} seconds and was stopped",
                        self.timeout.as_secs()
                    )));
                }
                if measured.elapsed() >= AREA_CHECK {
                    measured = Instant::now();
                    let measured_size = area_size(&work, most);
                    if let Err(hidden) = &measured_size {
                        stop_group(&mut child);
                        let _ = child.wait();
                        return Err(self.bad(format!(
                            "it made a folder in its work area that lsh cannot read ({}), and it was stopped; a worker leaves every folder it makes readable",
                            hidden.strip_prefix(&work).unwrap_or(hidden).display()
                        )));
                    }
                    let (bytes, entries) = measured_size.unwrap_or_default();
                    if bytes > most.0 || entries > most.1 {
                        stop_group(&mut child);
                        let _ = child.wait();
                        return Err(self.bad(format!(
                            "its work area grew past {} MiB or {} entries more than lsh put in it, and it was stopped; a worker writes only its outputs and what it needs to make them",
                            self.area_growth.0 / (1024 * 1024),
                            self.area_growth.1
                        )));
                    }
                }
                std::thread::sleep(pause);
                pause = (pause * 2).min(Duration::from_millis(20));
            };
            // Anything the worker started and left running is stopped too,
            // before its outputs are read.
            stop_group(&mut child);
            if file_too_large(&status) {
                return Err(Error::invalid(
                    failed,
                    format!(
                        "the worker was stopped ({status}) for writing a file past its size limit; no output may be larger than {} MiB",
                        MAX_ARTIFACT_BYTES / (1024 * 1024)
                    ),
                ));
            }
            if !status.success() {
                let tail = last_bytes(&mut stderr, 4096);
                let said = String::from_utf8_lossy(&tail);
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
            // A process the worker started in a group of its own survives the
            // kill. `out` is moved out of its reach, and must be a folder,
            // not a link to one, before anything in it is read.
            if folder_identity(&work).ok() != Some(made) {
                return Err(self.bad(
                    "its work folder was replaced while it ran, so its outputs are not taken; a worker writes inside its work folder and never removes or replaces it",
                ));
            }
            let (bytes, entries) = area_size(&work, most)
                .map_err(|_| self.bad("its work area cannot be read after the worker stopped"))?;
            if bytes > most.0 || entries > most.1 {
                return Err(self.bad("its work area exceeded the size or entry limit"));
            }
            let out = held.join("out");
            fs::rename(work.join("out"), &out).map_err(|error| {
                self.bad(format!("its output folder out cannot be taken: {error}"))
            })?;
            if !fs::symlink_metadata(&out)?.file_type().is_dir() {
                return Err(self.bad("its output folder out is not a folder"));
            }
            collect(&out)
        })();
        remove_area(&area);
        sentinel.finish();
        result
    }

    /// Reads a file the worker left, if it is a regular file (not a link, a
    /// pipe or a device) of at most `limit` bytes. The file opened must be
    /// the one looked at: same device and inode, so nothing was swapped in
    /// between.
    fn read_left(&self, path: &Path, what: &str, limit: u64) -> Result<Vec<u8>, Error> {
        let not_regular = || self.bad(format!("its {what} {} is not a regular file", shown(path)));
        let meta = fs::symlink_metadata(path)
            .map_err(|_| self.bad(format!("it left no {what} {}", shown(path))))?;
        if !meta.file_type().is_file() {
            return Err(not_regular());
        }
        let mut options = fs::OpenOptions::new();
        options.read(true);
        // Never follow a link, and never wait on a pipe swapped in after the look.
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::custom_flags(
            &mut options,
            libc::O_NOFOLLOW | libc::O_NONBLOCK,
        );
        let file = options.open(path).map_err(|_| not_regular())?;
        let opened = file.metadata()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if (opened.dev(), opened.ino()) != (meta.dev(), meta.ino()) {
                return Err(not_regular());
            }
        }
        if !opened.file_type().is_file() {
            return Err(not_regular());
        }
        let mut bytes = Vec::new();
        file.take(limit.saturating_add(1)).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > limit {
            return Err(self.bad(format!(
                "its {what} {} is larger than {limit} bytes",
                shown(path)
            )));
        }
        Ok(bytes)
    }

    fn read_report<T: serde::de::DeserializeOwned>(&self, path: &Path) -> Result<T, Error> {
        let bytes = self.read_left(path, "report", MAX_REPORT_BYTES)?;
        serde_json::from_slice(&bytes)
            .map_err(|error| self.bad(format!("its report cannot be parsed: {error}")))
    }

    fn read_step(&self, path: &Path) -> Result<Vec<u8>, Error> {
        self.read_left(path, "output", MAX_ARTIFACT_BYTES)
    }
}

/// Writes the worker's request into its work area.
fn write_request(work: &Path, request: &serde_json::Value) -> Result<(), Error> {
    Ok(fs::write(
        work.join("request.json"),
        serde_json::to_vec(request)?,
    )?)
}

/// The bytes (file lengths) and entries under `folder`, never following a
/// link. The count stops once either passes `most`. A folder removed during
/// the count is skipped; a folder that is there but cannot be listed (the
/// worker took away its permissions, which would hide what it writes there)
/// is given back as the error.
#[cfg(unix)]
fn area_size(folder: &Path, most: (u64, u64)) -> Result<(u64, u64), PathBuf> {
    use rustix::fs::{open, openat, statat, AtFlags, Dir, FileType, Mode, OFlags};
    use rustix::io::Errno;
    use std::os::unix::ffi::OsStrExt;

    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let root = open(folder, flags, Mode::empty())
        .and_then(Dir::new)
        .map_err(|_| folder.to_owned())?;
    let (mut bytes, mut entries) = (0u64, 0u64);
    let mut stack = vec![(root, folder.to_owned())];
    while let Some((listing, path)) = stack.last_mut() {
        let Some(entry) = listing.next() else {
            stack.pop();
            continue;
        };
        let entry = entry.map_err(|_| path.clone())?;
        let name = entry.file_name();
        if matches!(name.to_bytes(), b"." | b"..") {
            continue;
        }
        let next = path.join(std::ffi::OsStr::from_bytes(name.to_bytes()));
        let fd = listing.fd().map_err(|_| path.clone())?;
        let info = match statat(fd, name, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(info) => info,
            Err(Errno::NOENT) => continue,
            Err(_) => return Err(next),
        };
        entries = entries.saturating_add(1);
        if FileType::from_raw_mode(info.st_mode) == FileType::Directory {
            match openat(fd, name, flags, Mode::empty()).and_then(Dir::new) {
                Ok(listing) => stack.push((listing, next)),
                Err(Errno::NOENT | Errno::NOTDIR | Errno::LOOP) => continue,
                Err(_) => return Err(next),
            }
        } else {
            bytes = bytes.saturating_add(u64::try_from(info.st_size).unwrap_or_default());
        }
        if bytes > most.0 || entries > most.1 {
            return Ok((bytes, entries));
        }
    }
    Ok((bytes, entries))
}

#[cfg(not(unix))]
fn area_size(folder: &Path, most: (u64, u64)) -> Result<(u64, u64), PathBuf> {
    let (mut bytes, mut entries) = (0u64, 0u64);
    let mut folders = vec![folder.to_path_buf()];
    while let Some(folder) = folders.pop() {
        let listing = match fs::read_dir(&folder) {
            Ok(listing) => listing,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return Err(folder),
        };
        for entry in listing.flatten() {
            entries = entries.saturating_add(1);
            let Ok(meta) = fs::symlink_metadata(entry.path()) else {
                continue;
            };
            if meta.file_type().is_dir() {
                folders.push(entry.path());
            } else {
                bytes = bytes.saturating_add(meta.len());
            }
            if bytes > most.0 || entries > most.1 {
                return Ok((bytes, entries));
            }
        }
    }
    Ok((bytes, entries))
}

/// True when the worker was stopped for writing past its file-size limit.
fn file_too_large(status: &std::process::ExitStatus) -> bool {
    #[cfg(unix)]
    {
        std::os::unix::process::ExitStatusExt::signal(status) == Some(libc::SIGXFSZ)
    }
    #[cfg(not(unix))]
    {
        let _ = status;
        false
    }
}

/// Removes the work area. If a folder in it cannot be opened or emptied (the
/// worker took away its permissions), every folder in it is made the owner's
/// to open again, never following a link, and the removal is tried again.
fn remove_area(area: &Path) {
    if fs::remove_dir_all(area).is_ok() {
        return;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut folders = vec![area.to_path_buf()];
        while let Some(folder) = folders.pop() {
            let Ok(meta) = fs::symlink_metadata(&folder) else {
                continue;
            };
            if !meta.file_type().is_dir() {
                continue;
            }
            // Only a folder the owner cannot open is changed.
            if meta.permissions().mode() & 0o700 != 0o700
                && fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).is_err()
            {
                continue;
            }
            if let Ok(listing) = fs::read_dir(&folder) {
                folders.extend(listing.flatten().map(|entry| entry.path()));
            }
        }
    }
    let _ = fs::remove_dir_all(area);
}

/// A folder's device and inode, looked at without following a link. A link,
/// or anything that is not a folder, gives an error.
fn folder_identity(path: &Path) -> std::io::Result<(u64, u64)> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.file_type().is_dir() {
        return Err(std::io::Error::other("not a folder"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok((meta.dev(), meta.ino()))
    }
    #[cfg(not(unix))]
    {
        Ok((0, 0))
    }
}

/// The file's name, for a refusal.
fn shown(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The last `count` bytes of an open file, or nothing if it cannot be read.
fn last_bytes(file: &mut fs::File, count: u64) -> Vec<u8> {
    let mut bytes = Vec::new();
    let length = file.metadata().map(|meta| meta.len()).unwrap_or(0);
    let start = length.saturating_sub(count);
    if file.seek(SeekFrom::Start(start)).is_ok() {
        let _ = file.take(count).read_to_end(&mut bytes);
    }
    bytes
}

/// Starts the worker's program (its arguments) once `lsh` writes a line, with
/// nothing on its standard input. If `lsh` ends first, the pipe closes and the
/// program never starts: so no worker runs that the sentinel was not told of.
/// The generic worker runs under a file-size limit of `FILE_BLOCKS`.
const START: &str = "read -r go || exit 1; ulimit -f 131074 || exit 1; exec \"$@\" </dev/null";
#[cfg(target_os = "linux")]
const DESIGN_START: &str = "read -r go || exit 1; ulimit -c 0 && ulimit -t 240 && ulimit -v 2097152 && ulimit -f 131074 && ulimit -n 128 || exit 1; exec \"$@\" </dev/null";
#[cfg(not(target_os = "linux"))]
const DESIGN_START: &str = "read -r go || exit 1; ulimit -c 0 && ulimit -t 240 && ulimit -f 131074 && ulimit -n 128 || exit 1; exec \"$@\" </dev/null";

/// Cleans up after a worker if `lsh` stops while it runs. The worker leads a
/// process group of its own, so a Ctrl-C or a TERM signal sent to `lsh` does
/// not reach it. The sentinel is a small shell in a group of its own, also out
/// of reach of Ctrl-C, that reads from a pipe `lsh` holds. When `lsh` ends for
/// any reason (a signal, even KILL, or a crash), the pipe closes; unless `lsh`
/// first said the run is done, the sentinel kills the worker's group and
/// removes the work area. No signal handler is installed.
struct Sentinel {
    child: Option<Child>,
    pipe: Option<ChildStdin>,
    watching: bool,
}

/// `$1` is the folder that holds the work area. The first line read is the worker's process group
/// (empty when no worker was started), the second is `done` after a normal end.
const SENTINEL: &str = "trap '' INT HUP TERM
group=''; done=''
read -r group
read -r done
if [ \"$done\" != done ]; then
  case \"$group\" in
    ''|*[!0-9]*) ;;
    *) /bin/kill -KILL -- \"-$group\" 2>/dev/null ;;
  esac
  chmod -R u+rwx -- \"$1\" 2>/dev/null
  rm -rf -- \"$1\"
fi
";

impl Sentinel {
    #[cfg(unix)]
    fn start(area: &Path) -> std::io::Result<Self> {
        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", SENTINEL, "lsh-worker-sentinel"])
            .arg(area)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        let mut child = command.spawn()?;
        let pipe = child.stdin.take();
        Ok(Self {
            child: Some(child),
            pipe,
            watching: false,
        })
    }

    #[cfg(not(unix))]
    fn start(_area: &Path) -> std::io::Result<Self> {
        Ok(Self {
            child: None,
            pipe: None,
            watching: false,
        })
    }

    /// Names the worker's process group (its leader's id).
    fn watch(&mut self, worker: &Child) {
        if let Some(pipe) = self.pipe.as_mut() {
            let _ = writeln!(pipe, "{}", worker.id());
            let _ = pipe.flush();
        }
        self.watching = true;
    }

    /// The run ended normally: the worker's group is stopped and the work area
    /// removed already, so the sentinel leaves without doing anything.
    fn finish(&mut self) {
        if let Some(mut pipe) = self.pipe.take() {
            let said = if self.watching { "done\n" } else { "\ndone\n" };
            let _ = pipe.write_all(said.as_bytes());
        }
        if let Some(mut child) = self.child.take() {
            let _ = child.wait();
        }
    }
}

/// Stops the worker and every process it started: the worker leads its own
/// process group, and the whole group is killed.
fn stop_group(child: &mut Child) {
    #[cfg(unix)]
    {
        let _ = Command::new("/bin/kill")
            .args(["-KILL", "--", &format!("-{}", child.id())])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill();
}

impl DesignWorker for ProcessWorker {
    fn id(&self) -> WorkerId {
        self.current()
    }

    fn rebuild(&self, input: &RebuildInput<'_>) -> Result<BTreeMap<String, Vec<u8>>, Error> {
        for path in input.files.keys() {
            check_source_path(path)?;
        }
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
                write_request(work, &request)
            },
            |out| {
                let mut outputs = BTreeMap::new();
                let mut remaining = 2 * MAX_ARTIFACT_BYTES;
                for entry in fs::read_dir(out)? {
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
                    let bytes =
                        self.read_left(&path, "output", MAX_ARTIFACT_BYTES.min(remaining))?;
                    remaining -= bytes.len() as u64;
                    outputs.insert(name.to_owned(), bytes);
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
        self.current()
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
                write_request(work, &request)
            },
            |out| self.read_report(&out.join("facts.json")),
        )
    }

    fn read_assembly(&self, step: &[u8]) -> Result<Vec<TreePart>, Error> {
        self.run(
            "STEP assembly",
            |work| {
                fs::write(work.join("assembly.step"), step)?;
                let request = serde_json::json!({ "mode": "read", "file": "assembly.step" });
                write_request(work, &request)
            },
            |out| {
                let tree: TreeFile = self.read_report(&out.join("tree.json"))?;
                // The hub imports at most MAX_LINES distinct parts (one product
                // line each); refuse a longer tree before reading its files.
                if tree.parts.len() > MAX_LINES {
                    return Err(self.bad(format!(
                        "its tree lists {} parts; 1 to {MAX_LINES} can be imported",
                        tree.parts.len()
                    )));
                }
                let mut parts = Vec::with_capacity(tree.parts.len());
                for entry in tree.parts {
                    let plain = !entry.file.is_empty()
                        && entry.file != "."
                        && entry.file != ".."
                        && entry
                            .file
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
                    if !plain {
                        return Err(self.bad("its tree names a file outside its output folder"));
                    }
                    parts.push(TreePart {
                        name: entry.name,
                        step: self.read_step(&out.join(&entry.file))?,
                        placements: entry.placements,
                    });
                }
                Ok(parts)
            },
        )
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_design_worker_cannot_read_host_data_and_refuses_output_links() {
        let root = tempfile::tempdir().unwrap();
        let canaries: Vec<_> = ["hub.json", "shop.json", "other-tenant.step"]
            .map(|path| root.path().join(path))
            .into_iter()
            .collect();
        for path in &canaries {
            fs::write(path, "private").unwrap();
        }
        let script = root.path().join("probe.py");
        fs::write(
            &script,
            format!(
                "import os, pathlib, resource, sys\nw = pathlib.Path(sys.argv[1])\n\
                 assert pathlib.Path(os.environ['HOME']) == w / 'tmp'\n\
                 assert set(os.environ) <= {{'PATH', 'PWD', 'LANG', 'LC_CTYPE', 'HOME', 'TMPDIR', 'XDG_CONFIG_HOME', 'XDG_CACHE_HOME', 'XDG_DATA_HOME', 'XDG_RUNTIME_DIR', 'PYTHONNOUSERSITE', 'PYTHONDONTWRITEBYTECODE', 'PYTHONHASHSEED'}}, sorted(os.environ)\n\
                 assert resource.getrlimit(resource.RLIMIT_AS) == (2**31, 2**31)\n\
                 assert resource.getrlimit(resource.RLIMIT_NOFILE) == (128, 128)\n\
                 for path in {:?}:\n    try:\n        pathlib.Path(path).read_text()\n    except PermissionError:\n        continue\n    raise SystemExit('read ' + path)\n\
                 (w / 'out' / 'proof.step').write_text('ok')\n\
                 if (w / 'source' / 'link.sc').exists():\n    (w / 'out' / 'link.step').symlink_to({:?})\n",
                canaries, canaries[0]
            ),
        )
        .unwrap();
        let declaration = root.path().join("worker.json");
        fs::write(
            &declaration,
            serde_json::json!({
                "name": "probe", "version": "1", "command": ["/usr/bin/python3", script],
                "sandbox": "linux", "timeout_seconds": 5,
            })
            .to_string(),
        )
        .unwrap();
        let worker = ProcessWorker::load("design worker", &declaration).unwrap();
        let rebuild = |entry: &str| {
            worker.rebuild(&RebuildInput {
                files: &BTreeMap::from([(entry.to_owned(), Vec::new())]),
                entry,
                parameters: &BTreeMap::new(),
            })
        };
        assert!(rebuild("../other-tenant.step").is_err());
        assert_eq!(rebuild("proof.sc").unwrap()["proof"], b"ok");
        let error = rebuild("link.sc").unwrap_err().to_string();
        assert!(error.contains("not a regular file"), "{error}");
    }

    #[cfg(unix)]
    #[test]
    fn a_design_worker_is_stopped_at_its_wall_clock_timeout() {
        let root = tempfile::tempdir().unwrap();
        let declaration = root.path().join("worker.json");
        fs::write(
            &declaration,
            serde_json::json!({
                "name": "probe", "version": "1",
                "command": ["/bin/sh", "-c", "while :; do :; done"],
                "sandbox": "none", "timeout_seconds": 1,
            })
            .to_string(),
        )
        .unwrap();
        let worker = ProcessWorker::load("design worker", &declaration).unwrap();
        let error = worker
            .run("design source", |_| Ok(()), |_| Ok(()))
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("did not finish within 1 seconds"),
            "{error}"
        );
    }

    /// An assembly may have up to MAX_LINES parts (the product line limit),
    /// not the design worker's MAX_OUTPUTS.
    #[test]
    fn an_assembly_tree_is_limited_by_the_product_line_limit() {
        let folder = tempfile::tempdir().unwrap();
        let count = folder.path().join("count");
        let script = folder.path().join("worker.sh");
        fs::write(
            &script,
            format!(
                r#"n=$(cat '{}')
printf 'ISO-10303-21;\nEND-ISO-10303-21;\n' > "$1/out/p.step"
{{ printf '{{"parts":['; i=0; while [ $i -lt $n ]; do
  [ $i -gt 0 ] && printf ','
  printf '{{"file":"p.step","name":"p%d","placements":[]}}' $i
  i=$((i+1)); done; printf ']}}'; }} > "$1/out/tree.json"
"#,
                count.display()
            ),
        )
        .unwrap();
        let declaration = folder.path().join("worker.json");
        let text = serde_json::json!({
            "name": "w", "version": "1", "command": ["/bin/sh", script],
            "sandbox": "none", "timeout_seconds": 60
        });
        fs::write(&declaration, text.to_string()).unwrap();
        let worker = ProcessWorker::load("assembly worker", &declaration).unwrap();
        let read = |n: usize| {
            fs::write(&count, n.to_string()).unwrap();
            worker.read_assembly(b"ISO-10303-21;")
        };
        const { assert!(MAX_OUTPUTS < 100 && 100 < MAX_LINES) };
        assert_eq!(read(100).unwrap().len(), 100);
        let refused = read(MAX_LINES + 1).unwrap_err().to_string();
        assert!(
            refused.contains(&format!("1 to {MAX_LINES} can be imported")),
            "{refused}"
        );
    }

    #[test]
    fn a_pinned_file_changed_after_loading_is_refused_rather_than_run_under_the_old_version() {
        let folder = tempfile::tempdir().unwrap();
        let script = folder.path().join("worker.sh");
        fs::write(&script, "exit 0\n").unwrap();
        let declaration = folder.path().join("worker.json");
        let text = serde_json::json!({
            "name": "w", "version": "1", "command": ["/bin/sh", script],
            "pin": ["worker.sh"], "sandbox": "none", "timeout_seconds": 5
        });
        fs::write(&declaration, text.to_string()).unwrap();
        let worker = ProcessWorker::load("design worker", &declaration).unwrap();
        assert!(worker.run("design source", |_| Ok(()), |_| Ok(())).is_ok());
        fs::write(&script, "echo changed; exit 0\n").unwrap();
        let refused = worker
            .run("design source", |_| Ok(()), |_| Ok(()))
            .unwrap_err();
        assert!(refused.to_string().contains("changed"), "{refused}");
    }

    /// If `lsh` ends after starting the worker but before telling the
    /// sentinel its group, the worker's program never runs.
    #[test]
    fn a_worker_whose_start_was_not_confirmed_never_runs_its_program() {
        let folder = tempfile::tempdir().unwrap();
        let marker = folder.path().join("ran.txt");
        let script = folder.path().join("worker.sh");
        fs::write(&script, format!("touch '{}'\n", marker.display())).unwrap();
        let declaration = folder.path().join("worker.json");
        let text = serde_json::json!({
            "name": "w", "version": "1", "command": ["/bin/sh", script],
            "sandbox": "none", "timeout_seconds": 5
        });
        fs::write(&declaration, text.to_string()).unwrap();
        let worker = ProcessWorker::load("design worker", &declaration).unwrap();
        let work = folder.path().join("work");
        fs::create_dir_all(work.join("tmp")).unwrap();
        let (mut command, _stderr) = worker.command_in(&work).unwrap();
        let mut child = command.spawn().unwrap();
        drop(child.stdin.take());
        assert!(!child.wait().unwrap().success());
        assert!(!marker.exists(), "the program ran without the go-ahead");
    }

    /// A worker that makes a folder `lsh` cannot list, to hide what it
    /// writes there from the size check, is stopped. A process that can list
    /// any folder (root, as most cloud agents run) sees inside the hidden
    /// folder, so there the worker is stopped by the size check instead.
    #[test]
    fn a_worker_that_hides_a_folder_from_the_size_check_is_stopped() {
        let probe = tempfile::tempdir().unwrap();
        let shut = probe.path().join("shut");
        fs::create_dir(&shut).unwrap();
        fs::set_permissions(&shut, std::os::unix::fs::PermissionsExt::from_mode(0o300)).unwrap();
        let lists_any_folder = fs::read_dir(&shut).is_ok();

        let folder = tempfile::tempdir().unwrap();
        let script = folder.path().join("worker.sh");
        fs::write(
            &script,
            "mkdir \"$1/h\"; chmod 300 \"$1/h\"\ni=0; while :; do i=$((i+1)); head -c 65536 /dev/zero > \"$1/h/f$i\"; sleep 0.01; done\n",
        )
        .unwrap();
        let declaration = folder.path().join("worker.json");
        let text = serde_json::json!({
            "name": "w", "version": "1", "command": ["/bin/sh", script],
            "sandbox": "none", "timeout_seconds": 20
        });
        fs::write(&declaration, text.to_string()).unwrap();
        let mut worker = ProcessWorker::load("design worker", &declaration).unwrap();
        worker.area_growth = (1024 * 1024, u64::MAX);
        let started = Instant::now();
        let refused = worker
            .run("design source", |_| Ok(()), |_| Ok(()))
            .unwrap_err();
        let text = refused.to_string();
        if lists_any_folder {
            assert!(
                text.contains("cannot read") || text.contains("grew past"),
                "{refused}"
            );
        } else {
            assert!(text.contains("cannot read"), "{refused}");
        }
        assert!(started.elapsed() < Duration::from_secs(10), "{refused}");
    }

    /// A Python worker hashes strings the same way on every run, so a set
    /// it iterates gives the same order and the same bytes on a rebuild.
    #[test]
    fn a_worker_runs_with_a_fixed_python_hash_seed() {
        let folder = tempfile::tempdir().unwrap();
        let script = folder.path().join("worker.sh");
        fs::write(
            &script,
            "echo \"seed=$PYTHONHASHSEED\" > \"$1/out/seed.txt\"\n",
        )
        .unwrap();
        let declaration = folder.path().join("worker.json");
        let text = serde_json::json!({
            "name": "w", "version": "1", "command": ["/bin/sh", script],
            "sandbox": "none", "timeout_seconds": 5
        });
        fs::write(&declaration, text.to_string()).unwrap();
        let worker = ProcessWorker::load("design worker", &declaration).unwrap();
        let said = worker
            .run(
                "design source",
                |_| Ok(()),
                |out| Ok(fs::read_to_string(out.join("seed.txt"))?),
            )
            .unwrap();
        assert_eq!(said.trim(), "seed=0");
    }

    /// A timeout too long to add to the clock is refused, not a panic.
    #[test]
    fn a_timeout_too_long_for_the_clock_is_refused() {
        let folder = tempfile::tempdir().unwrap();
        let script = folder.path().join("worker.sh");
        fs::write(&script, "exit 0\n").unwrap();
        let declaration = folder.path().join("worker.json");
        let text = serde_json::json!({
            "name": "w", "version": "1", "command": ["/bin/sh", script],
            "sandbox": "none", "timeout_seconds": u64::MAX
        });
        fs::write(&declaration, text.to_string()).unwrap();
        let worker = ProcessWorker::load("design worker", &declaration).unwrap();
        let refused = worker
            .run("design source", |_| Ok(()), |_| Ok(()))
            .unwrap_err();
        assert!(refused.to_string().contains("timeout"), "{refused}");
    }

    /// The file-size limit in `START` is `FILE_BLOCKS` (whose size against
    /// the output limits is checked when compiled).
    #[test]
    fn the_file_size_limit_is_set_and_lies_above_every_output_limit() {
        assert!(
            START.contains(&format!("ulimit -f {FILE_BLOCKS} ")),
            "{START}"
        );
    }

    /// A worker whose work area keeps growing, in bytes or in entries, is
    /// stopped while it runs, and the run is refused with the stated size.
    #[test]
    fn a_worker_whose_work_area_grows_too_far_is_stopped() {
        let folder = tempfile::tempdir().unwrap();
        for (growth, body) in [
            (
                (1024 * 1024, u64::MAX),
                "i=0; while :; do i=$((i+1)); head -c 65536 /dev/zero > \"$1/tmp/f$i\"; sleep 0.01; done\n",
            ),
            (
                (u64::MAX, 50),
                "i=0; while :; do i=$((i+1)); : > \"$1/tmp/e$i\"; sleep 0.01; done\n",
            ),
        ] {
            let script = folder.path().join("worker.sh");
            fs::write(&script, body).unwrap();
            let declaration = folder.path().join("worker.json");
            let text = serde_json::json!({
                "name": "w", "version": "1", "command": ["/bin/sh", script],
                "sandbox": "none", "timeout_seconds": 20
            });
            fs::write(&declaration, text.to_string()).unwrap();
            let mut worker = ProcessWorker::load("design worker", &declaration).unwrap();
            worker.area_growth = growth;
            let started = Instant::now();
            let refused = worker
                .run("design source", |_| Ok(()), |_| Ok(()))
                .unwrap_err();
            assert!(refused.to_string().contains("grew past"), "{refused}");
            assert!(started.elapsed() < Duration::from_secs(10), "{refused}");
        }
    }

    /// The program and every file the command names go into the version on
    /// each run, pinned or not, so a changed script is never recorded under
    /// the old version.
    #[test]
    fn the_program_and_the_files_it_names_are_hashed_into_the_version_on_each_run() {
        let folder = tempfile::tempdir().unwrap();
        let program = folder.path().join("worker.sh");
        fs::write(&program, "#!/bin/sh\nexit 0\n").unwrap();
        fs::set_permissions(
            &program,
            std::os::unix::fs::PermissionsExt::from_mode(0o755),
        )
        .unwrap();
        let data = folder.path().join("data.txt");
        fs::write(&data, "one").unwrap();
        let declaration = folder.path().join("worker.json");
        let text = serde_json::json!({
            "name": "w", "version": "1", "command": [program, data],
            "sandbox": "none", "timeout_seconds": 5
        });
        fs::write(&declaration, text.to_string()).unwrap();
        // Neither file is pinned: the worker is still accepted.
        let worker = ProcessWorker::load("design worker", &declaration).unwrap();
        let version = || DesignWorker::id(&worker).version;
        worker.run("design source", |_| Ok(()), |_| Ok(())).unwrap();
        let first = version();
        assert!(first.starts_with("1+"), "{first}");
        fs::write(&data, "two").unwrap();
        worker.run("design source", |_| Ok(()), |_| Ok(())).unwrap();
        let second = version();
        assert_ne!(first, second);
        fs::write(&program, "#!/bin/sh\n# changed\nexit 0\n").unwrap();
        worker.run("design source", |_| Ok(()), |_| Ok(())).unwrap();
        assert_ne!(version(), second);
    }
}
