use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    sync_cli_sidecar();
    tauri_build::build();
}

/// Keep the bundled CLI in lockstep with the GUI. A stale sidecar can make
/// the desktop application appear to ignore newer database/listing features.
fn sync_cli_sidecar() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let repo_root = manifest_dir
        .parent()
        .and_then(|path| path.parent())
        .expect("GUI manifest should be two levels below the repository root")
        .to_path_buf();
    let cli_manifest = repo_root.join("iphonemagic/Cargo.toml");
    let profile = env::var("PROFILE").unwrap_or_else(|_| "debug".into());
    let target = env::var("TARGET").expect("TARGET");
    let target_dir = env::var("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| repo_root.join("iphonemagic/target"));
    let target_subdir = if target == env::var("HOST").unwrap_or_default() {
        PathBuf::new()
    } else {
        PathBuf::from(&target)
    };
    let source = target_dir
        .join(target_subdir)
        .join(&profile)
        .join("iphonemagic");

    if !source.is_file() {
        let mut cargo = Command::new("cargo");
        cargo.args(["build", "--manifest-path"]);
        cargo.arg(&cli_manifest);
        if profile == "release" {
            cargo.arg("--release");
        }
        if target != env::var("HOST").unwrap_or_default() {
            cargo.args(["--target", &target]);
        }
        let status = cargo.status().expect("run cargo to build the CLI sidecar");
        assert!(status.success(), "building the CLI sidecar failed");
    }

    let sidecar_dir = manifest_dir.join("binaries");
    fs::create_dir_all(&sidecar_dir).expect("create Tauri sidecar directory");
    let sidecar = sidecar_dir.join(format!("iphonemagic-{target}"));
    fs::copy(&source, &sidecar).unwrap_or_else(|error| {
        panic!(
            "copy {} to {}: {error}",
            source.display(),
            sidecar.display()
        )
    });
    println!("cargo:rerun-if-changed={}", cli_manifest.display());
}
