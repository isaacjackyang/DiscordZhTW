use std::{
    ffi::OsString,
    fs,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
};
use windows::{
    core::{w, Interface, Result as WinResult, HSTRING},
    Win32::{
        Foundation::{ERROR_ALREADY_EXISTS, E_INVALIDARG},
        Storage::FileSystem::MoveFileW,
        System::Com::{
            CoCreateGuid, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
            IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, STGM_READ,
        },
        UI::Shell::{
            FOLDERID_Desktop, IShellLinkW, SHGetKnownFolderPath, ShellLink, KF_FLAG_DEFAULT,
        },
    },
};

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}

pub(super) fn ensure(exe: &Path) -> Result<(), String> {
    ensure_at(exe, None).map_err(|e| e.to_string())
}

fn ensure_at(exe: &Path, location: Option<&Path>) -> WinResult<()> {
    let working_dir = exe.parent().ok_or(E_INVALIDARG)?;
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let _apartment = Apartment;
        let desktop = if let Some(dir) = location {
            dir.to_owned()
        } else {
            // The user's Desktop may be redirected to OneDrive or another drive.
            let raw = SHGetKnownFolderPath(&FOLDERID_Desktop, KF_FLAG_DEFAULT, None)?;
            let path = PathBuf::from(OsString::from_wide(raw.as_wide()));
            CoTaskMemFree(Some(raw.as_ptr().cast()));
            path
        };
        let path = desktop.join("Discord 繁中翻譯.lnk");
        let destination = HSTRING::from(path.as_path());
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        let file: IPersistFile = link.cast()?;
        if path.try_exists()? {
            file.Load(&destination, STGM_READ)?;
            let mut target = vec![0u16; 32768];
            link.GetPath(&mut target, std::ptr::null_mut(), 0)?;
            let len = target.iter().position(|&c| c == 0).unwrap_or(target.len());
            if OsString::from_wide(&target[..len]).eq_ignore_ascii_case(exe.as_os_str()) {
                return Ok(());
            }
            return Err(ERROR_ALREADY_EXISTS.to_hresult().into());
        }

        let target = HSTRING::from(exe);
        link.SetPath(&target)?;
        link.SetWorkingDirectory(&HSTRING::from(working_dir))?;
        link.SetIconLocation(&target, 0)?;
        link.SetDescription(w!("Discord 繁中翻譯"))?;

        // MoveFileW never replaces an unrelated link created during installation.
        let temp = desktop.join(format!("DiscordZhTW-{:?}.lnk", CoCreateGuid()?));
        let pending = HSTRING::from(temp.as_path());
        let result = file
            .Save(&pending, false)
            .and_then(|_| MoveFileW(&pending, &destination));
        if result.is_err() {
            let _ = fs::remove_file(temp);
        }
        result
    }
}

#[test]
fn create_once_and_preserve_unrelated_shortcuts() {
    let dir = std::env::temp_dir().join(format!("DiscordZhTW-link-{:?}", unsafe {
        CoCreateGuid().unwrap()
    }));
    fs::create_dir(&dir).unwrap();
    let target = dir.join("翻譯 程式.exe");
    fs::write(&target, []).unwrap();
    let link = dir.join("Discord 繁中翻譯.lnk");
    ensure_at(&target, Some(&dir)).unwrap();
    let original = fs::read(&link).unwrap();
    assert!(!original.is_empty());
    ensure_at(&target, Some(&dir)).unwrap();
    assert!(ensure_at(&dir.join("other.exe"), Some(&dir)).is_err());
    assert_eq!(fs::read(&link).unwrap(), original);
    fs::remove_file(link).unwrap();
    fs::remove_file(target).unwrap();
    fs::remove_dir(dir).unwrap();
}
