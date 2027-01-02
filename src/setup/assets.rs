//! Pinned, independently reusable downloads. Nothing from a ZIP is run
//! until both the archive and the individual files have passed validation.
use super::{download, Installer, Progress, Result};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    time::Instant,
};

const HF: &str = "https://huggingface.co/tencent/HY-MT1.5-1.8B-GGUF/resolve/265b2e615a7dc9b06c435dc878829ad99a512ba2";
const GH: &str = "https://github.com/ggml-org/llama.cpp/releases/download/b13837";

#[derive(Clone, Copy)]
pub(super) struct Asset {
    root: &'static str,
    pub name: &'static str,
    pub size: u64,
    pub sha: &'static str,
}

pub(super) const MODEL: Asset = Asset {
    root: HF,
    name: "HY-MT1.5-1.8B-Q6_K.gguf",
    size: 1_474_785_216,
    sha: "c3819200ab9a79cb29b9a05ce8920e2eb01ae7ce520094fc5b57356494f3c641",
};
pub(super) const LICENSE: Asset = Asset {
    root: HF,
    name: "License.txt",
    size: 16_270,
    sha: "d7d9db858500ac9073f4b5decef8e208454357226f535f65079ce4376047569f",
};
pub(super) const CPU: Asset = Asset {
    root: GH,
    name: "llama-b13837-bin-win-cpu-x64.zip",
    size: 27_825_826,
    sha: "34849d991854bd5c1fe021415e14e872ff58152adc56b51ac91d1e5d3fbe7883",
};
pub(super) const CUDA: Asset = Asset {
    root: GH,
    name: "llama-b13837-bin-win-cuda-13.5-x64.zip",
    size: 230_843_571,
    sha: "565b7095dcf6aa1154ea77426acefb35ebf25437a4ea297b58ffe38ccb31dfc8",
};
pub(super) const CUDART: Asset = Asset {
    root: GH,
    name: "cudart-llama-bin-win-cuda-13.5-x64.zip",
    size: 426_314_199,
    sha: "c2bf4cc202bfbaaa7a0b75f5082457c3811326947bb216059b72839d844e9cba",
};

#[derive(PartialEq, Eq, Debug, Clone, Copy)]
pub(super) enum Group {
    Common,
    Backend,
    Libraries,
}

pub(super) struct Component {
    pub name: &'static str,
    pub sha: &'static str,
    pub group: Group,
}

pub(super) fn components() -> impl Iterator<Item = Component> {
    include_str!("runtime-b13837.sha256").lines().map(|line| {
        let (sha, name) = line.split_once("  ").expect("embedded runtime manifest");
        let group = match name {
            "ggml-cuda.dll" => Group::Backend,
            "cublas64_13.dll" | "cublasLt64_13.dll" | "cudart64_13.dll" => Group::Libraries,
            _ => Group::Common,
        };
        Component { name, sha, group }
    })
}

fn verified(hash: Sha256, digest: &str) -> bool {
    let bytes = hash.finalize();
    digest.len() == 2 * bytes.len()
        && bytes
            .iter()
            .zip(digest.as_bytes().as_chunks::<2>().0)
            .all(|(byte, hex)| {
                std::str::from_utf8(hex).is_ok_and(|s| u8::from_str_radix(s, 16) == Ok(*byte))
            })
}

#[test]
fn hashes_match_only_complete_expected_data() {
    let mut h = Sha256::new();
    h.update(b"abc");
    let sha = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    assert!(verified(h.clone(), sha));
    assert!(!verified(h.clone(), &sha[..62]));
    assert!(!verified(h, MODEL.sha));
}

#[test]
fn manifest_has_three_independent_groups_and_safe_filenames() {
    let mut names = std::collections::HashSet::new();
    for item in components() {
        assert!(names.insert(item.name));
        assert!(item
            .name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)));
        assert!(!item.name.contains(".."));
        assert!(item.sha.len() == 64 && item.sha.bytes().all(|b| b.is_ascii_hexdigit()));
    }
    for (group, n) in [
        (Group::Common, 23),
        (Group::Backend, 1),
        (Group::Libraries, 3),
    ] {
        assert_eq!(components().filter(|e| e.group == group).count(), n);
    }
}

impl Installer<'_> {
    fn verifying(&self) -> &'static str {
        self.ui.pick(
            "驗證檔案",
            "ファイルを検証中",
            "Verifying",
            "Verificando",
            "파일 확인 중",
        )
    }

    // Stream large files and throttle updates to the window. A receipt allows
    // subsequent launches to skip reading unchanged multi-GB files entirely.
    pub(super) fn matches(&mut self, path: &Path, sha: &str) -> Result<bool> {
        self.check()?;
        if !path.try_exists()? {
            return Ok(false);
        }
        let mut input = File::open(path)?;
        let total = input.metadata()?.len();
        let mut hash = Sha256::new();
        let mut buf = vec![0; 512 * 1024];
        let mut done = 0;
        let mut last = Instant::now();
        let label = format!(
            "{}  ·  {}",
            self.verifying(),
            path.file_name().unwrap_or_default().to_string_lossy()
        );
        loop {
            self.check()?;
            let n = input.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hash.update(&buf[..n]);
            done += n as u64;
            if last.elapsed().as_millis() >= 90 {
                (self.report)(Progress {
                    label: label.clone(),
                    done,
                    total,
                    speed: 0.,
                });
                last = Instant::now();
            }
        }
        Ok(verified(hash, sha))
    }

    // The model's partial path is shared with installations made by v2.6.
    // Cancelled transfers and verified archives survive a restart or retry.
    pub(super) fn acquire(&mut self, dir: &Path, asset: Asset) -> Result<PathBuf> {
        self.check()?;
        fs::create_dir_all(dir)?;
        let dest = dir.join(asset.name);
        if dest.metadata().is_ok_and(|m| m.len() == asset.size) && self.matches(&dest, asset.sha)? {
            return Ok(dest);
        }
        let partial = dir.join(format!("{}.partial", asset.name));
        if self.offline {
            if partial.metadata().is_ok_and(|m| m.len() == asset.size)
                && self.matches(&partial, asset.sha)?
            {
                fs::rename(&partial, &dest)?;
                return Ok(dest);
            }
            return Err(format!("Offline · {}", asset.name).into());
        }
        let url = format!("{}/{}", asset.root, asset.name);
        let verb = self.ui.pick(
            "下載中",
            "ダウンロード中",
            "Downloading",
            "Descargando",
            "다운로드 중",
        );
        let label = format!("{verb}  ·  {}", asset.name);
        let resumed = partial.metadata().is_ok_and(|m| m.len() > 0);
        for attempt in 0..=1 {
            self.check()?;
            let mut first = None;
            let mut start = Instant::now();
            download::fetch(&url, &partial, asset.size, self.cancel, &mut |done| {
                if first.is_some_and(|n| n > done) {
                    first = None;
                    start = Instant::now();
                }
                let offset = *first.get_or_insert(done);
                let elapsed = start.elapsed().as_secs_f64();
                let speed = if elapsed > 0.25 {
                    (done - offset) as f64 / elapsed
                } else {
                    0.
                };
                (self.report)(Progress {
                    label: label.clone(),
                    done,
                    total: asset.size,
                    speed,
                });
            })
            .map_err(|e| format!("{}\n{e}", asset.name))?;
            if self.matches(&partial, asset.sha)? {
                self.check()?;
                fs::rename(&partial, &dest)?;
                return Ok(dest);
            }
            // Do not loop on a damaged full-length partial. Only a stale
            // prefix warrants a single automatic retry from byte zero.
            fs::remove_file(&partial)?;
            if !resumed || attempt == 1 {
                break;
            }
        }
        Err(format!("SHA-256  ×  {}", asset.name).into())
    }

    pub(super) fn unpack(&mut self, asset: Asset, files: &[Component]) -> Result<()> {
        let cache = self.home.join("Downloads");
        let path = self.acquire(&cache, asset)?;
        let label = self.ui.pick(
            "安裝翻譯引擎",
            "翻訳エンジンをインストール中",
            "Installing translation engine",
            "Instalando el motor de traducción",
            "번역 엔진 설치 중",
        );
        let runtime = self.home.join("Runtime");
        fs::create_dir_all(&runtime)?;
        let mut archive = zip::ZipArchive::new(File::open(&path)?)?;
        let mut buf = vec![0; 512 * 1024];
        // Never construct a destination from an untrusted archive entry.
        // Only extract the exact files in our compiled-in allowlist.
        for file in files {
            self.check()?;
            self.status(format!("{label}  ·  {}", file.name));
            let mut src = archive.by_name(file.name)?;
            let tmp = cache.join(format!("{}.installing", file.name));
            let mut out = File::create(&tmp)?;
            let mut hash = Sha256::new();
            loop {
                self.check()?;
                let n = src.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                out.write_all(&buf[..n])?;
                hash.update(&buf[..n]);
            }
            out.sync_all()?;
            drop(out);
            if !verified(hash, file.sha) {
                return Err(format!("SHA-256  ×  {}", file.name).into());
            }
            fs::rename(&tmp, runtime.join(file.name))?;
        }
        drop(archive);
        let _ = fs::remove_file(path);
        Ok(())
    }
}
