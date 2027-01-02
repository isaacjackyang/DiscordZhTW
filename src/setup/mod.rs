//! First launch, upgrades and repair. The same executable is both installer
//! and translator. All paths are per-user; no shell or elevation is required.
mod assets;
mod download;
mod gpu;
mod shortcut;
mod ui;

use crate::{engine::DeviceChoice, language::Language, model, wide};
use assets::{components, Group, CPU, CUDA, CUDART, LICENSE, MODEL};
use serde_json::{json, Value};
use std::{
    env, fs,
    os::windows::fs::MetadataExt,
    path::Path,
    process::Command,
    ptr::null_mut,
    sync::atomic::{AtomicBool, Ordering},
};
use windows_sys::{
    core::w,
    Win32::UI::WindowsAndMessaging::{
        FindWindowW, MessageBoxW, IDRETRY, MB_ICONWARNING, MB_RETRYCANCEL,
    },
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const EXE: &str = r"App\DiscordZhTW.exe";
const RECEIPT: &str = "installation.json";
const VC_NAMES: [&str; 3] = ["msvcp140.dll", "vcruntime140.dll", "vcruntime140_1.dll"];
#[cfg(bundled_vc)]
const VC_FILES: [&[u8]; 3] = [
    include_bytes!(concat!(env!("OUT_DIR"), "/msvcp140.dll")),
    include_bytes!(concat!(env!("OUT_DIR"), "/vcruntime140.dll")),
    include_bytes!(concat!(env!("OUT_DIR"), "/vcruntime140_1.dll")),
];
const NOTICES: &[(&str, &[u8])] = &[
    (
        r"App\OpenCC\LICENSE.txt",
        include_bytes!("../../OpenCC/LICENSE.txt"),
    ),
    (
        r"App\OpenCC\NOTICE.txt",
        include_bytes!("../../OpenCC/NOTICE.txt"),
    ),
    (
        r"App\THIRD-PARTY-NOTICES.txt",
        include_bytes!("../../THIRD-PARTY-NOTICES.txt"),
    ),
];

struct Progress {
    label: String,
    done: u64,
    total: u64,
    speed: f64,
}

struct Installer<'a> {
    home: &'a Path,
    ui: Language,
    offline: bool,
    cancel: &'a AtomicBool,
    report: &'a mut dyn FnMut(Progress),
}

// A receipt is only a quick change detector, never the source of URLs,
// destination filenames or trusted hashes. Unknown or modified files are
// rechecked against the embedded hashes before any downloads are attempted.
fn snapshot(home: &Path, cuda: bool) -> Option<Value> {
    let mut files = serde_json::Map::new();
    let mut add = |name: &str| {
        let meta = home.join(name).metadata().ok()?;
        if !meta.is_file() || meta.len() == 0 {
            return None;
        }
        files.insert(name.to_owned(), json!([meta.len(), meta.last_write_time()]));
        Some(())
    };
    add(EXE)?;
    for &(name, _) in NOTICES {
        add(name)?;
    }
    let system = system_dir()?;
    for name in VC_NAMES {
        if !system.join(name).is_file() || home.join("Runtime").join(name).is_file() {
            add(&format!("Runtime/{name}"))?;
        }
    }
    for asset in [LICENSE, MODEL] {
        add(&format!("Models/{}", asset.name))?;
    }
    for c in components().filter(|c| cuda || c.group == Group::Common) {
        add(&format!("Runtime/{}", c.name))?;
    }
    Some(json!({"version":env!("CARGO_PKG_VERSION"),"cuda":cuda,"files":files}))
}

fn ready(home: &Path) -> bool {
    let Ok(data) = fs::read(home.join(RECEIPT)) else {
        return false;
    };
    let Ok(receipt) = serde_json::from_slice::<Value>(&data) else {
        return false;
    };
    receipt["cuda"]
        .as_bool()
        .and_then(|cuda| snapshot(home, cuda))
        .is_some_and(|s| s == receipt)
}

fn write_changed(path: &Path, bytes: &[u8]) -> Result<()> {
    if fs::read(path).is_ok_and(|v| v == bytes) {
        return Ok(());
    }
    fs::create_dir_all(path.parent().unwrap())?;
    let temp = path.with_added_extension("installing");
    fs::write(&temp, bytes)?;
    fs::rename(temp, path)?;
    Ok(())
}

fn system_dir() -> Option<std::path::PathBuf> {
    env::var_os("SystemRoot").map(|dir| std::path::PathBuf::from(dir).join("System32"))
}

// The UI links its CRT statically. Only the external inference engine
// needs these DLLs, and only on systems without the VC++ runtime.
fn ensure_engine_crt(system: &Path, runtime: &Path) -> Result<()> {
    for name in VC_NAMES {
        let dest = runtime.join(name);
        if system.join(name).is_file() || dest.is_file() {
            continue;
        }
        #[cfg(bundled_vc)]
        {
            let i = VC_NAMES.iter().position(|n| *n == name).unwrap();
            write_changed(&dest, VC_FILES[i])?;
        }
        #[cfg(not(bundled_vc))]
        return Err(format!(
            "Microsoft Visual C++ x64 ({name})\nhttps://aka.ms/vs/17/release/vc_redist.x64.exe"
        )
        .into());
    }
    Ok(())
}

#[test]
#[cfg(bundled_vc)]
fn only_provision_missing_vc_files_in_runtime() {
    let root = env::temp_dir().join(format!("DiscordZhTW-vc-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let runtime = root.join("Runtime");
    fs::write(root.join(VC_NAMES[0]), b"existing").unwrap();
    ensure_engine_crt(&root, &runtime).unwrap();
    assert!(!runtime.join(VC_NAMES[0]).exists());
    for (name, data) in VC_NAMES.into_iter().zip(VC_FILES).skip(1) {
        assert!(data.starts_with(b"MZ"));
        assert!(fs::read(runtime.join(name)).unwrap() == data);
    }
    assert_eq!(fs::read(root.join(VC_NAMES[0])).unwrap(), b"existing");
    fs::remove_dir_all(root).unwrap();
}

fn same_file(a: &Path, b: &Path) -> bool {
    a == b
        || a.canonicalize()
            .is_ok_and(|left| b.canonicalize().is_ok_and(|right| left == right))
}

fn same_program(src: &Path, dest: &Path) -> bool {
    same_file(src, dest)
        || dest.metadata().is_ok_and(|d| {
            src.metadata().is_ok_and(|s| s.len() == d.len())
                && fs::read(src)
                    .is_ok_and(|bytes| fs::read(dest).is_ok_and(|current| current == bytes))
        })
}

fn install_program(home: &Path, src: &Path) -> Result<()> {
    for &(name, bytes) in NOTICES {
        write_changed(&home.join(name), bytes)?;
    }
    let dest = home.join(EXE);
    if same_program(src, &dest) {
        return Ok(());
    }
    let tmp = home.join(r"App\DiscordZhTW.installing");
    fs::copy(src, &tmp)?;
    if !same_program(src, &tmp) {
        return Err("EXE copy failed".into());
    }
    if dest.try_exists()? {
        let backup = home.join("Previous");
        fs::create_dir_all(&backup)?;
        let name = backup.join(format!(
            "DiscordZhTW-{}.exe",
            dest.metadata()?.last_write_time()
        ));
        if !name.try_exists()? {
            fs::copy(&dest, name)?;
        }
    }
    fs::rename(tmp, dest)?;
    Ok(())
}

impl Installer<'_> {
    fn check(&self) -> Result<()> {
        if self.cancel.load(Ordering::Relaxed) {
            Err("Canceled".into())
        } else {
            Ok(())
        }
    }
    fn status(&mut self, label: impl Into<String>) {
        (self.report)(Progress {
            label: label.into(),
            done: 0,
            total: 0,
            speed: 0.,
        });
    }

    fn install_runtime(&mut self, cuda: bool) -> Result<()> {
        let dir = self.home.join("Runtime");
        let mut common = Vec::new();
        let mut backend = Vec::new();
        let mut libs = Vec::new();
        for file in components().filter(|c| cuda || c.group == Group::Common) {
            if !self.matches(&dir.join(file.name), file.sha)? {
                match file.group {
                    Group::Common => common.push(file),
                    Group::Backend => backend.push(file),
                    Group::Libraries => libs.push(file),
                }
            }
        }
        // Both b13837 packages contain identical CPU files. A missing shared
        // DLL alone only needs the small CPU package, even on a GPU system.
        if !backend.is_empty() {
            backend.append(&mut common);
            self.unpack(CUDA, &backend)?;
        } else if !common.is_empty() {
            self.unpack(CPU, &common)?;
        }
        if !libs.is_empty() {
            self.unpack(CUDART, &libs)?;
        }
        Ok(())
    }

    fn install(&mut self, source: &Path, cpu_only: bool) -> Result<()> {
        let ui = self.ui;
        self.status(ui.pick(
            "偵測顯示卡與檢查既有檔案",
            "GPU と既存ファイルを確認中",
            "Checking GPUs and existing files",
            "Comprobando GPU y archivos existentes",
            "GPU 및 기존 파일 확인 중",
        ));
        self.check()?;
        let gpu = if cpu_only { None } else { gpu::detect() };
        let target = gpu.as_deref().unwrap_or("CPU");
        self.status(format!(
            "{}  ·  {target}",
            ui.pick(
                "檢查翻譯引擎",
                "エンジンを確認中",
                "Checking engine",
                "Comprobando el motor",
                "엔진 확인 중"
            )
        ));
        let cuda = gpu.is_some();
        ensure_engine_crt(
            &system_dir().ok_or("Windows System32")?,
            &self.home.join("Runtime"),
        )?;
        self.install_runtime(cuda)?;
        let models = self.home.join("Models");
        self.acquire(&models, LICENSE)?;
        self.acquire(&models, MODEL)?;
        self.check()?;
        self.status(ui.pick(
            "安裝主程式",
            "アプリをインストール中",
            "Installing the application",
            "Instalando la aplicación",
            "앱 설치 중",
        ));
        install_program(self.home, source)?;
        let receipt = snapshot(self.home, cuda).ok_or("Incomplete installation")?;
        write_changed(&self.home.join(RECEIPT), &serde_json::to_vec(&receipt)?)?;
        Ok(())
    }
}

pub fn install_only() -> bool {
    env::args_os().skip(1).any(|a| a == "--install-only")
}

/// True means this process should enter the translator's main message loop.
pub fn prepare() -> Result<bool> {
    let source = env::current_exe()?;
    let home = model::home();
    let dest = home.join(EXE);
    let quiet = install_only();
    let repair = env::args_os().skip(1).any(|a| a == "--repair");
    let same = same_file(&source, &dest);
    if same && !repair && ready(&home) {
        return Ok(!quiet);
    }
    fs::create_dir_all(&home)?;
    let guard = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(home.join("setup.lock"))?;
    guard.try_lock()?;
    if repair || !ready(&home) || !same_program(&source, &dest) {
        let ui = model::Prefs::load().ui_language;
        if !quiet && !same && dest.is_file() {
            let prompt=ui.pick("請先儲存草稿並關閉舊版翻譯窗，再按「重試」繼續安裝。",
                "下書きを保存し、以前の翻訳画面を閉じてから再試行してください。",
                "Save your draft and close the previous translator window, then click Retry.",
                "Guarda el borrador y cierra el traductor anterior. Pulsa Reintentar para continuar.",
                "초안을 저장하고 이전 번역 창을 닫은 후 다시 시도하세요.");
            unsafe {
                while !FindWindowW(w!("DiscordZhTW.Rust.Main"), std::ptr::null()).is_null() {
                    if MessageBoxW(
                        null_mut(),
                        wide(prompt).as_ptr(),
                        wide(ui.title()).as_ptr(),
                        MB_ICONWARNING | MB_RETRYCANCEL,
                    ) != IDRETRY
                    {
                        return Ok(false);
                    }
                }
            }
        }
        let cpu = DeviceChoice::startup_override() == Some(DeviceChoice::Cpu);
        let offline = env::args_os().skip(1).any(|a| a == "--offline");
        let root = home.clone();
        let src = source.clone();
        let work = move |cancel: &AtomicBool, report: &mut dyn FnMut(Progress)| {
            Installer {
                home: &root,
                ui,
                offline,
                cancel,
                report,
            }
            .install(&src, cpu)
            .map_err(|e| e.to_string())
        };
        if quiet {
            work(&AtomicBool::new(false), &mut |_| {})?;
        } else if !ui::run(ui, work)? {
            return Ok(false);
        }
        if !env::args_os().skip(1).any(|arg| arg == "--no-shortcut") {
            if let Err(e) = shortcut::ensure(&dest) {
                let msg = ui.pick(
                    "已安裝，但無法建立桌面捷徑",
                    "インストール済みですがショートカットを作成できません",
                    "Installed, but the desktop shortcut could not be created",
                    "Instalado, pero no se pudo crear el acceso directo",
                    "설치되었지만 바로 가기를 만들 수 없습니다",
                );
                if quiet {
                    return Err(format!("{msg}\n{e}").into());
                }
                unsafe {
                    MessageBoxW(
                        null_mut(),
                        wide(&format!("{msg}\n{e}")).as_ptr(),
                        wide(ui.title()).as_ptr(),
                        MB_ICONWARNING,
                    );
                }
            }
        }
    }
    drop(guard);
    if quiet {
        return Ok(false);
    }
    if same {
        return Ok(true);
    }
    Command::new(dest)
        .args(env::args_os().skip(1).filter(|a| a != "--repair"))
        .current_dir(home.join("App"))
        .spawn()?;
    Ok(false)
}
