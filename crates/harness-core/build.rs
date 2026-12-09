use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn git_bytes(dir: &Path, args: &[&str]) -> Option<Vec<u8>> {
    let output = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .output()
        .ok()?;
    output.status.success().then_some(output.stdout)
}

fn git_output(dir: &Path, args: &[&str]) -> Option<String> {
    let text = String::from_utf8(git_bytes(dir, args)?).ok()?;
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn watch_git_path(dir: &Path, git_rel: &str, only_if_exists: bool) -> Option<PathBuf> {
    let raw = git_output(dir, &["rev-parse", "--git-path", git_rel])?;
    let path = dir.join(raw);
    if !only_if_exists || path.exists() {
        println!("cargo:rerun-if-changed={}", path.display());
        Some(path)
    } else {
        None
    }
}

fn watch_worktree(dir: &Path) -> Option<()> {
    let root = PathBuf::from(git_output(dir, &["rev-parse", "--show-toplevel"])?);
    let tracked = git_bytes(
        &root,
        &[
            "ls-files",
            "--cached",
            "-z",
            "--",
            "crates",
            "Cargo.toml",
            "Cargo.lock",
        ],
    )?;
    for file in tracked
        .split(|byte| *byte == 0)
        .filter(|file| !file.is_empty())
    {
        if let Ok(file) = std::str::from_utf8(file) {
            if !file.contains(['\r', '\n']) {
                println!("cargo:rerun-if-changed={}", root.join(file).display());
            }
        }
    }
    Some(())
}

fn main() {
    println!("cargo:rerun-if-env-changed=HARNESS_COMMIT");
    println!("cargo:rerun-if-changed=build.rs");

    let manifest_dir = env::var_os("CARGO_MANIFEST_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));

    if let Some(head_path) = watch_git_path(&manifest_dir, "HEAD", true) {
        if let Ok(head) = fs::read_to_string(&head_path) {
            if let Some(reference) = head.trim().strip_prefix("ref:") {
                let reference = reference.trim();
                if !reference.is_empty() {
                    // Always watch the active ref even when packed, so creating
                    // the loose ref on the next commit triggers a rebuild.
                    watch_git_path(&manifest_dir, reference, false);
                }
            }
        }
    }
    watch_git_path(&manifest_dir, "packed-refs", true);
    watch_git_path(&manifest_dir, "index", true);
    watch_worktree(&manifest_dir);

    let supplied = env::var("HARNESS_COMMIT")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty());
    let dirty = git_bytes(
        &manifest_dir,
        &[
            "status",
            "--porcelain",
            "--untracked-files=no",
            "-z",
            "--",
            "crates",
            "Cargo.toml",
            "Cargo.lock",
        ],
    )
    .map(|changes| !changes.is_empty());
    let mut commit = supplied
        .or_else(|| {
            dirty?;
            git_output(&manifest_dir, &["rev-parse", "HEAD"])
        })
        .unwrap_or_default();
    if dirty == Some(true) && !commit.is_empty() && !commit.ends_with("-dirty") {
        commit.push_str("-dirty");
    }

    println!("cargo:rustc-env=HARNESS_COMMIT={commit}");
}
