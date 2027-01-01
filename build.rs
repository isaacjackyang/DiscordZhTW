use std::{env, fs, path::PathBuf, process::Command};

fn main() {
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
