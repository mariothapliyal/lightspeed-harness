use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn git_output(dir: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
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

fn main() {
    println!("cargo:rerun-if-env-changed=HARNESS_COMMIT");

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

    let commit = env::var("HARNESS_COMMIT")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .or_else(|| git_output(&manifest_dir, &["rev-parse", "HEAD"]))
        .unwrap_or_default();

    println!("cargo:rustc-env=HARNESS_COMMIT={commit}");
}
