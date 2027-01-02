//! The real single-file executable, with a private per-test installation root.
//! Never starts the Discord reader, changes the system desktop or installs
//! anything into the actual user's profile.
#![cfg(windows)]

use std::{
    fs,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Output},
};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

const PROGRAM: &str = env!("CARGO_BIN_EXE_DiscordZhTW");

fn install(root: &Path, flags: &[&str]) -> Output {
    assert_ne!(
        fs::canonicalize(root).unwrap(),
        fs::canonicalize(std::env::var_os("LOCALAPPDATA").unwrap()).unwrap()
    );
    Command::new(PROGRAM)
        .env("LOCALAPPDATA", root)
        .creation_flags(CREATE_NO_WINDOW)
        .args(["--install-only", "--no-shortcut"])
        .args(flags)
        .output()
        .unwrap()
}

#[test]
fn no_network_when_offline_and_no_incomplete_app() {
    let dir = std::env::temp_dir().join(format!("DiscordZhTW-Offline-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let output = install(&dir, &["--cpu", "--offline"]);
    assert!(!output.status.success());
    let app = dir.join("DiscordZhTW");
    assert!(!app.join(r"App\DiscordZhTW.exe").exists());
    assert!(!app.join("installation.json").exists());
    assert!(!app
        .join(r"Downloads\llama-b13837-bin-win-cpu-x64.zip.partial")
        .exists());
    fs::remove_dir_all(dir).unwrap();
}

// Provide a disposable fixture under a separate test directory. The upgrade
// fixture has legacy Models/Runtime and preferences.json, the fresh one has
// partial CPU and model downloads. Never allow a fixture in the real install.
fn fixture(name: &str) -> PathBuf {
    let dir = fs::canonicalize(
        PathBuf::from(std::env::var_os("DISCORD_ZHTW_TEST_FIXTURES").unwrap()).join(name),
    )
    .unwrap();
    let live = fs::canonicalize(std::env::var_os("LOCALAPPDATA").unwrap())
        .unwrap()
        .join("DiscordZhTW");
    assert!(!dir.starts_with(live));
    assert!(dir.join("DiscordZhTW").is_dir());
    dir
}

fn check_install(dir: &Path, flags: &[&str]) -> serde_json::Value {
    let result = install(dir, flags);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let root = dir.join("DiscordZhTW");
    assert!(fs::read(PROGRAM).unwrap() == fs::read(root.join(r"App\DiscordZhTW.exe")).unwrap());
    let receipt: serde_json::Value =
        serde_json::from_slice(&fs::read(root.join("installation.json")).unwrap()).unwrap();
    assert_eq!(receipt["version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(
        receipt["files"]["Models/HY-MT1.5-1.8B-Q6_K.gguf"][0],
        1_474_785_216u64
    );
    receipt
}

#[test]
#[ignore = "requires a disposable previous installation in DISCORD_ZHTW_TEST_FIXTURES/upgrade"]
fn reuse_legacy_install_without_network() {
    let dir = fixture("upgrade");
    let base = dir.join("DiscordZhTW");
    let paths: Vec<_> = ["Runtime", "Models"]
        .into_iter()
        .flat_map(|d| fs::read_dir(base.join(d)).unwrap())
        .map(|e| e.unwrap().path())
        .chain([base.join("preferences.json")])
        .collect();
    let snapshot = || {
        paths
            .iter()
            .map(|p| {
                let f = p.metadata().unwrap();
                (f.len(), f.modified().unwrap())
            })
            .collect::<Vec<_>>()
    };
    let before = snapshot();
    let receipt = check_install(&dir, &["--offline", "--repair"]);
    assert_eq!(receipt, check_install(&dir, &["--offline"]));
    assert_eq!(before, snapshot());
    assert!(!base.join("Downloads").exists());
    eprintln!(
        "CUDA {}, {} existing files unchanged",
        receipt["cuda"],
        paths.len()
    );
}

#[test]
#[ignore = "requires disposable partial downloads in DISCORD_ZHTW_TEST_FIXTURES/fresh and HTTPS"]
fn cpu_resume_and_reopen_offline() {
    let dir = fixture("fresh");
    let base = dir.join("DiscordZhTW");
    let receipt = check_install(&dir, &["--cpu"]);
    assert_eq!(receipt["cuda"], false);
    assert!(base.join(r"Runtime\llama-server.exe").is_file());
    assert!(!base.join(r"Runtime\ggml-cuda.dll").exists());
    assert!(!base
        .join(r"Models\HY-MT1.5-1.8B-Q6_K.gguf.partial")
        .exists());
    assert_eq!(receipt, check_install(&dir, &["--cpu", "--offline"]));
}
