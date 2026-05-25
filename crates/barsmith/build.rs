use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    let repo_root = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap())
        .parent()
        .and_then(|path| path.parent())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));

    emit_workspace_rerun_directives(&repo_root);
    emit_git_rerun_directives(&repo_root);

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

fn emit_workspace_rerun_directives(repo_root: &Path) {
    for path in [
        repo_root.join("Cargo.lock"),
        repo_root.join("Cargo.toml"),
        repo_root.join("crates"),
        repo_root.join("example"),
    ] {
        println!("cargo:rerun-if-changed={}", path.display());
    }
}

fn emit_git_rerun_directives(repo_root: &Path) {
    let Some(git_dir) = git_dir(repo_root) else {
        return;
    };
    let head_path = git_dir.join("HEAD");
    println!("cargo:rerun-if-changed={}", head_path.display());
    println!(
        "cargo:rerun-if-changed={}",
        git_dir.join("packed-refs").display()
    );
    println!("cargo:rerun-if-changed={}", git_dir.join("index").display());

    if let Some(ref_path) = current_head_ref(&head_path) {
        println!(
            "cargo:rerun-if-changed={}",
            git_dir.join(ref_path).display()
        );
    }
}

fn git_dir(repo_root: &Path) -> Option<PathBuf> {
    let dot_git = repo_root.join(".git");
    if dot_git.is_dir() {
        return Some(dot_git);
    }

    let git_file = fs::read_to_string(&dot_git).ok()?;
    let path = git_file.trim().strip_prefix("gitdir:")?.trim();
    let path = PathBuf::from(path);
    Some(if path.is_absolute() {
        path
    } else {
        repo_root.join(path)
    })
}

fn current_head_ref(head_path: &Path) -> Option<String> {
    let head = fs::read_to_string(head_path).ok()?;
    head.trim()
        .strip_prefix("ref:")
        .map(str::trim)
        .map(str::to_owned)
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
