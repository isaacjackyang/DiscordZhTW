use std::{env, fs, path::PathBuf, process::Command};

fn main() {
    // Official standalone builds can supply the VS x64 app-local CRT for
    // llama-server. Never take redistributable files from System32 or PATH.
    println!("cargo:rerun-if-env-changed=DISCORD_ZHTW_VC_REDIST");
    println!("cargo:rustc-check-cfg=cfg(bundled_vc)");
    if let Some(dir) = env::var_os("DISCORD_ZHTW_VC_REDIST") {
        let dir = PathBuf::from(dir);
        assert!(dir.is_absolute());
        for name in ["msvcp140.dll", "vcruntime140.dll", "vcruntime140_1.dll"] {
            let src = dir.join(name);
            println!("cargo:rerun-if-changed={}", src.display());
            fs::copy(
                src,
                PathBuf::from(env::var_os("OUT_DIR").unwrap()).join(name),
            )
            .expect("x64 VC redistributable");
        }
        println!("cargo:rustc-cfg=bundled_vc");
    }
    for file in ["Translate.ico", "native.rc", "app.manifest"] {
        println!("cargo:rerun-if-changed={file}");
    }
    let base =
        PathBuf::from(env::var_os("ProgramFiles(x86)").unwrap()).join(r"Windows Kits\10\bin");
    let rc = fs::read_dir(base)
        .expect("Windows SDK")
        .flatten()
        .map(|d| d.path().join(r"x64\rc.exe"))
        .filter(|p| p.is_file())
        .max()
        .expect("rc.exe");
    let output = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("native.res");
    let status = Command::new(rc)
        .args(["/nologo", "/fo"])
        .arg(&output)
        .arg("native.rc")
        .status()
        .unwrap();
    assert!(status.success());
    println!("cargo:rustc-link-arg-bin=DiscordZhTW={}", output.display());
    println!("cargo:rustc-link-arg-bin=DiscordZhTW=/MANIFEST:NO");
}
