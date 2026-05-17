use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    let repo_root = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap())
        .parent()
        .and_then(|path| path.parent())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));

    println!(
        "cargo:rerun-if-changed={}",
        repo_root.join(".git/HEAD").display()
    );

    if let Some(sha) = git_output(&repo_root, &["rev-parse", "--short=12", "HEAD"]) {
        println!("cargo:rustc-env=BARSMITH_GIT_SHA={sha}");
    }

    if let Some(tag) = git_output(&repo_root, &["describe", "--tags", "--exact-match", "HEAD"]) {
        println!("cargo:rustc-env=BARSMITH_GIT_TAG={tag}");
    }

    let dirty = Command::new("git")
        .current_dir(&repo_root)
        .args(["diff-index", "--quiet", "HEAD", "--"])
        .status()
        .map(|status| !status.success())
        .unwrap_or(true);
    println!("cargo:rustc-env=BARSMITH_GIT_DIRTY={dirty}");
}

fn git_output(repo_root: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .current_dir(repo_root)
        .args(args)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let value = String::from_utf8(output.stdout).ok()?.trim().to_string();
    (!value.is_empty()).then_some(value)
}
