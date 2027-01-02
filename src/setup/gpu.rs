//! Query the installed driver directly, before any CUDA runtime is downloaded.
use crate::engine::MIN_GPU_MIB;
use windows_sys::{
    core::{s, w},
    Win32::{
        Foundation::{FreeLibrary, HMODULE},
        System::LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32},
    },
};

struct Module(HMODULE);
impl Drop for Module {
    fn drop(&mut self) {
        unsafe {
            FreeLibrary(self.0);
        }
    }
}

// Conservative eligibility for the pinned CUDA 13 build. Use total memory
// here; the requested device and free memory are checked again at inference.
fn eligible(driver: i32, major: i32, minor: i32, mib: usize) -> bool {
    driver >= 13_000 && (major, minor) >= (7, 5) && mib >= MIN_GPU_MIB as usize
}

pub(super) fn detect() -> Option<String> {
    // SAFETY: resolve the cuda.h entry points only from the installed Windows
    // driver. All calls are synchronous, and the module outlives the pointers.
    unsafe {
        let handle = LoadLibraryExW(
            w!("nvcuda.dll"),
            std::ptr::null_mut(),
            LOAD_LIBRARY_SEARCH_SYSTEM32,
        );
        if handle.is_null() {
            return None;
        }
        let module = Module(handle);
        macro_rules! load {
            ($name:literal, $($arg:ty),+) => {
                std::mem::transmute::<unsafe extern "system" fn()->isize,unsafe extern "system" fn($($arg),+)->i32>(GetProcAddress(module.0,s!($name))?)
            };
        }
        let init = load!("cuInit", u32);
        let version = load!("cuDriverGetVersion", *mut i32);
        let count = load!("cuDeviceGetCount", *mut i32);
        let get = load!("cuDeviceGet", *mut i32, i32);
        let attr = load!("cuDeviceGetAttribute", *mut i32, i32, i32);
        let memory = load!("cuDeviceTotalMem_v2", *mut usize, i32);
        let name = load!("cuDeviceGetName", *mut u8, i32, i32);
        let (mut driver, mut devices) = (0, 0);
        if version(&mut driver) != 0 || driver < 13_000 || init(0) != 0 || count(&mut devices) != 0
        {
            return None;
        }
        for i in 0..devices {
            let (mut card, mut major, mut minor, mut bytes) = (0, 0, 0, 0);
            // CU_DEVICE_ATTRIBUTE_COMPUTE_CAPABILITY_MAJOR / MINOR.
            if get(&mut card, i) == 0
                && attr(&mut major, 75, card) == 0
                && attr(&mut minor, 76, card) == 0
                && memory(&mut bytes, card) == 0
                && eligible(driver, major, minor, bytes >> 20)
            {
                let mut buf = [0u8; 256];
                if name(buf.as_mut_ptr(), buf.len() as i32, card) == 0 {
                    let n = buf.iter().position(|v| *v == 0).unwrap_or(buf.len());
                    return Some(String::from_utf8_lossy(&buf[..n]).into_owned());
                }
                return Some("NVIDIA CUDA".into());
            }
        }
        None
    }
}

#[test]
fn cuda_requires_suitable_driver_architecture_and_memory() {
    assert!(!eligible(12080, 9, 0, 16384));
    assert!(!eligible(13050, 6, 1, 8192));
    assert!(!eligible(13050, 8, 6, 3072));
    assert!(eligible(13000, 7, 5, 4096));
    assert!(eligible(13050, 12, 0, 16384));
}
