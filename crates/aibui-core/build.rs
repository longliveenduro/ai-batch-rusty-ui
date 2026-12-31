//! Ermittelt `AIBUI_APP_VERSION` zur Build-Zeit aus `AIBUI_VERSION`, dem erreichbaren
//! Git-Tag (`v*`) oder dem Cargo-Manifest (`[workspace.package].version`).

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

#[allow(dead_code)]
#[path = "src/version.rs"]
mod version;

fn run_git(cwd: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn resolve_git_path(cwd: &Path, raw: &str) -> PathBuf {
    let path = PathBuf::from(raw);
    if path.is_absolute() {
        path
    } else {
        cwd.join(path)
    }
}

fn emit_rerun_if_exists(path: &Path) {
    if path.exists() {
        println!("cargo:rerun-if-changed={}", path.display());
    }
}

fn register_git_rerun_hints(manifest_dir: &Path) {
    let Some(git_dir_raw) = run_git(manifest_dir, &["rev-parse", "--git-dir"]) else {
        return;
    };
    let git_dir = resolve_git_path(manifest_dir, &git_dir_raw);
    let git_common_dir = run_git(manifest_dir, &["rev-parse", "--git-common-dir"])
        .map(|raw| resolve_git_path(manifest_dir, &raw))
        .unwrap_or_else(|| git_dir.clone());

    let head_path = git_dir.join("HEAD");
    emit_rerun_if_exists(&head_path);
    if let Ok(head_contents) = fs::read_to_string(&head_path)
        && let Some(ref_rel) = head_contents.trim().strip_prefix("ref: ")
    {
        emit_rerun_if_exists(&git_common_dir.join(ref_rel));
    }
    emit_rerun_if_exists(&git_common_dir.join("packed-refs"));
    emit_rerun_if_exists(&git_common_dir.join("refs").join("tags"));
}

fn non_empty_env(name: &str) -> Option<String> {
    env::var(name)
        .ok()
        .map(|val| val.trim().to_string())
        .filter(|val| !val.is_empty())
}

fn emit_embedded_drive_credentials() {
    println!("cargo:rerun-if-env-changed=AIBUI_DRIVE_CLIENT_ID");
    println!("cargo:rerun-if-env-changed=AIBUI_DRIVE_CLIENT_SECRET");
    println!("cargo:rerun-if-env-changed=AIBUI_DRIVE_PROJECT_ID");

    let client_id = non_empty_env("AIBUI_DRIVE_CLIENT_ID");
    let client_secret = non_empty_env("AIBUI_DRIVE_CLIENT_SECRET");
    let project_id = non_empty_env("AIBUI_DRIVE_PROJECT_ID");

    match (client_id, client_secret) {
        (Some(id), Some(secret)) => {
            println!("cargo:rustc-env=AIBUI_EMBEDDED_DRIVE_CLIENT_ID={id}");
            println!("cargo:rustc-env=AIBUI_EMBEDDED_DRIVE_CLIENT_SECRET={secret}");
            if let Some(proj) = project_id {
                println!("cargo:rustc-env=AIBUI_EMBEDDED_DRIVE_PROJECT_ID={proj}");
            }
        }
        (Some(_), None) | (None, Some(_)) => {
            println!(
                "cargo:warning=AIBUI_DRIVE_CLIENT_ID und AIBUI_DRIVE_CLIENT_SECRET müssen gemeinsam gesetzt sein – eingebettete Google-Drive-Credentials werden übersprungen."
            );
        }
        (None, None) => {}
    }
}

fn main() {
    println!("cargo:rerun-if-env-changed=AIBUI_VERSION");
    emit_embedded_drive_credentials();

    let manifest_dir = env::var_os("CARGO_MANIFEST_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    register_git_rerun_hints(&manifest_dir);

    let git_describe = run_git(
        &manifest_dir,
        &["describe", "--tags", "--match", "v[0-9]*", "--long"],
    );
    let env_version = env::var("AIBUI_VERSION").ok();
    let resolved = version::resolve_app_version(
        env_version.as_deref(),
        env!("CARGO_PKG_VERSION"),
        git_describe.as_deref(),
    );
    println!("cargo:rustc-env=AIBUI_APP_VERSION={resolved}");
}
