use super::Progress;
use crate::{
    chrome::Layout,
    document::{rgb, BACK},
    language::Language,
    wide,
};
use std::{
    ptr::{null, null_mut},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread,
    time::Instant,
};
use windows_sys::{
    core::w,
    Win32::{
        Foundation::*,
        Graphics::{Dwm::DwmSetWindowAttribute, Gdi::*},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Controls::{DRAWITEMSTRUCT, ODS_FOCUS, ODS_SELECTED},
            HiDpi::{AdjustWindowRectExForDpi, GetDpiForSystem},
            Input::KeyboardAndMouse::{EnableWindow, VK_ESCAPE},
            WindowsAndMessaging::*,
        },
    },
};

const CLASS: *const u16 = w!("DiscordZhTW.Rust.Setup");
const WIDTH: i32 = 544;
const HEIGHT: i32 = 242;

struct View {
    ui: Language,
    cancel: AtomicBool,
    progress: Mutex<Option<Progress>>,
    start: Instant,
}

fn cancel_label(ui: Language) -> &'static str {
    ui.pick("取消", "キャンセル", "Cancel", "Cancelar", "취소")
}

fn size(bytes: u64) -> String {
    if bytes >= 1_000_000_000 {
        format!("{:.2} GB", bytes as f64 / 1e9)
    } else if bytes >= 1_000_000 {
        format!("{:.1} MB", bytes as f64 / 1e6)
    } else {
        format!("{:.0} KB", bytes as f64 / 1e3)
    }
}

fn transfer(p: &Progress, ui: Language) -> String {
    if p.speed <= 0.0 || p.done >= p.total {
        return String::new();
    }
    let seconds = ((p.total - p.done) as f64 / p.speed).ceil() as u64;
    let left = ui.pick("剩餘", "残り", "Remaining", "Queda", "남은 시간");
    format!(
        "{}/s   ·   {left} {:02}:{:02}",
        size(p.speed as u64),
        seconds / 60,
        seconds % 60
    )
}

impl View {
    unsafe fn paint(&self, hwnd: HWND) {
        let mut ps = PAINTSTRUCT::default();
        let target = BeginPaint(hwnd, &mut ps);
        let dc = CreateCompatibleDC(target);
        let l = Layout::get(hwnd);
        let w = l.width;
        let bitmap = CreateCompatibleBitmap(target, l.px(w + 1), l.px(l.height + 1));
        let old = SelectObject(dc, bitmap);
        SetBkMode(dc, TRANSPARENT as i32);
        let ui = self.ui;
        let stopping = self.cancel.load(Ordering::Relaxed);
        let heading = if stopping {
            ui.pick(
                "正在取消…",
                "キャンセル中…",
                "Canceling…",
                "Cancelando…",
                "취소 중…",
            )
        } else {
            ui.pick(
                "正在安裝本機翻譯",
                "ローカル翻訳を準備中",
                "Setting up local translation",
                "Preparando la traducción local",
                "로컬 번역 설치 중",
            )
        };
        l.shape(dc, l.rect(0, 0, w + 1, l.height + 1), BACK, 0);
        l.text(
            dc,
            l.rect(24, 16, w - 138, 34),
            heading,
            0xf5f6ff,
            21,
            700,
            DT_LEFT,
        );
        let progress = self.progress.lock().unwrap_or_else(|e| e.into_inner());
        let status = progress.as_ref().map_or("", |p| p.label.as_str());
        l.text(
            dc,
            l.rect(24, 53, w - 48, 46),
            status,
            0xc9cee2,
            14,
            400,
            DT_LEFT | DT_WORDBREAK,
        );
        let track = w - 48;
        l.shape(dc, l.rect(24, 110, track, 9), 0x36394c, 5);
        if let Some(p) = progress.as_ref().filter(|p| p.total > 0) {
            let ratio = (p.done.min(p.total) as f64) / (p.total as f64);
            let percent = format!("{}%", (ratio * 100.0) as u32);
            l.text(
                dc,
                l.rect(w - 110, 16, 86, 34),
                &percent,
                0x90f0cd,
                21,
                700,
                DT_RIGHT,
            );
            let filled = (ratio * track as f64).round() as i32;
            if filled > 0 {
                l.shape(dc, l.rect(24, 110, filled, 9), 0x8888ff, 5);
            }
            let amount = format!("{} / {}", size(p.done), size(p.total));
            l.text(
                dc,
                l.rect(24, 127, 209, 28),
                &amount,
                0xc9cee2,
                13,
                600,
                DT_LEFT,
            );
            l.text(
                dc,
                l.rect(234, 127, w - 258, 28),
                &transfer(p, ui),
                0x90f0cd,
                13,
                600,
                DT_RIGHT,
            );
        } else {
            let phase = self.start.elapsed().as_secs_f32() * 3.0;
            let x = (1.0 - phase.cos()) * (track - 110) as f32 * 0.5;
            l.shape(dc, l.rect(24 + x as i32, 110, 110, 9), 0x8888ff, 5);
        }
        drop(progress);
        l.shape(dc, l.rect(0, 172, w + 1, 71), 0x20212b, 0);
        if !stopping {
            let hint = ui.pick(
                "安裝完成後會自動開啟翻譯窗。",
                "完了すると翻訳画面が開きます。",
                "The translator will open automatically.",
                "El traductor se abrirá automáticamente.",
                "설치 후 번역 창이 자동으로 열립니다.",
            );
            l.text(
                dc,
                l.rect(24, 177, w - 166, 60),
                hint,
                0xadb4cc,
                13,
                400,
                DT_LEFT | DT_WORDBREAK,
            );
        }
        BitBlt(
            target,
            0,
            0,
            l.px(w + 1),
            l.px(l.height + 1),
            dc,
            0,
            0,
            SRCCOPY,
        );
        SelectObject(dc, old);
        DeleteObject(bitmap);
        DeleteDC(dc);
        EndPaint(hwnd, &ps);
    }
}

unsafe extern "system" fn window(hwnd: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    // run() retains the Arc until after the window and all its children are gone.
    let Some(view) = (GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const View).as_ref() else {
        return DefWindowProcW(hwnd, msg, wp, lp);
    };
    match msg {
        WM_CLOSE | WM_COMMAND if msg == WM_CLOSE || wp == IDCANCEL as usize => {
            view.cancel.store(true, Ordering::Release);
            EnableWindow(GetDlgItem(hwnd, IDCANCEL), 0);
            InvalidateRect(hwnd, null(), 0);
        }
        WM_ERASEBKGND => return 1,
        WM_PAINT => view.paint(hwnd),
        WM_TIMER => {
            InvalidateRect(hwnd, null(), 0);
        }
        WM_DRAWITEM if wp == IDCANCEL as usize => {
            let item = &*(lp as *const DRAWITEMSTRUCT);
            let l = Layout::get(hwnd);
            let dc = item.hDC;
            l.shape(dc, item.rcItem, 0x20212b, 0);
            let pressed = item.itemState & (ODS_FOCUS | ODS_SELECTED) != 0;
            l.shape(
                dc,
                item.rcItem,
                if pressed { 0x5658c9 } else { 0x373c51 },
                7,
            );
            SetBkMode(dc, TRANSPARENT as i32);
            l.text(
                dc,
                item.rcItem,
                cancel_label(view.ui),
                0xf5f6ff,
                14,
                600,
                DT_CENTER,
            );
            return 1;
        }
        WM_DPICHANGED => {
            let r = *(lp as *const RECT);
            SetWindowPos(
                hwnd,
                null_mut(),
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        WM_SIZE if wp != SIZE_MINIMIZED as usize => {
            let l = Layout::get(hwnd);
            MoveWindow(
                GetDlgItem(hwnd, IDCANCEL),
                l.px(l.width - 128),
                l.px(189),
                l.px(104),
                l.px(36),
                1,
            );
        }
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    0
}

unsafe fn create(view: &View) -> Result<HWND, String> {
    let module = GetModuleHandleW(null());
    let class = WNDCLASSW {
        hInstance: module,
        lpfnWndProc: Some(window),
        lpszClassName: CLASS,
        hIcon: LoadIconW(module, std::ptr::without_provenance(1)),
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        ..Default::default()
    };
    if RegisterClassW(&class) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
        return Err(std::io::Error::last_os_error().to_string());
    }
    let style = WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;
    let dpi = GetDpiForSystem();
    let mut r = RECT {
        right: WIDTH * dpi as i32 / 96,
        bottom: HEIGHT * dpi as i32 / 96,
        ..Default::default()
    };
    AdjustWindowRectExForDpi(&mut r, style, 0, 0, dpi);
    let (width, height) = (r.right - r.left, r.bottom - r.top);
    let mut work = RECT::default();
    SystemParametersInfoW(SPI_GETWORKAREA, 0, (&mut work as *mut RECT).cast(), 0);
    let hwnd = CreateWindowExW(
        0,
        CLASS,
        wide(view.ui.title()).as_ptr(),
        style,
        (work.left + work.right - width) / 2,
        (work.top + work.bottom - height) / 2,
        width,
        height,
        null_mut(),
        null_mut(),
        module,
        null(),
    );
    if hwnd.is_null() {
        return Err(std::io::Error::last_os_error().to_string());
    }
    SetWindowLongPtrW(hwnd, GWLP_USERDATA, view as *const View as isize);
    for (attr, value) in [(20, 1u32), (35, rgb(0x20212b))] {
        DwmSetWindowAttribute(hwnd, attr, (&value as *const u32).cast(), 4);
    }
    let button = CreateWindowExW(
        0,
        w!("BUTTON"),
        wide(cancel_label(view.ui)).as_ptr(),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_OWNERDRAW as u32,
        0,
        0,
        0,
        0,
        hwnd,
        IDCANCEL as HMENU,
        module,
        null(),
    );
    if button.is_null() || SetTimer(hwnd, 17, 100, None) == 0 {
        let err = std::io::Error::last_os_error().to_string();
        DestroyWindow(hwnd);
        return Err(err);
    }
    SendMessageW(hwnd, WM_SIZE, SIZE_RESTORED as usize, 0);
    Ok(hwnd)
}

pub(super) fn run(
    ui: Language,
    worker: impl Fn(&AtomicBool, &mut dyn FnMut(Progress)) -> Result<(), String> + Send + 'static,
) -> Result<bool, String> {
    run_with(ui, worker, true, |hwnd, error, title| unsafe {
        MessageBoxW(
            hwnd,
            wide(error).as_ptr(),
            wide(title).as_ptr(),
            MB_ICONERROR | MB_RETRYCANCEL,
        ) == IDRETRY
    })
}

fn run_with(
    ui: Language,
    mut worker: impl Fn(&AtomicBool, &mut dyn FnMut(Progress)) -> Result<(), String> + Send + 'static,
    visible: bool,
    mut ask_retry: impl FnMut(HWND, &str, &str) -> bool,
) -> Result<bool, String> {
    let view = Arc::new(View {
        ui,
        cancel: AtomicBool::new(false),
        progress: Mutex::new(None),
        start: Instant::now(),
    });
    let hwnd = unsafe { create(&view)? };
    if visible {
        unsafe {
            ShowWindow(hwnd, SW_SHOW);
        }
    }
    let failed = ui.pick(
        "安裝失敗",
        "インストール失敗",
        "Setup failed",
        "Error de instalación",
        "설치 실패",
    );
    let result = loop {
        let state = view.clone();
        let task = thread::Builder::new().spawn(move || {
            // Keep only the latest report. A fast download cannot flood the UI queue.
            let res = worker(&state.cancel, &mut |p| {
                *state.progress.lock().unwrap_or_else(|e| e.into_inner()) = Some(p)
            });
            (worker, res)
        });
        let task = match task {
            Ok(t) => t,
            Err(e) => break Err(e.to_string()),
        };
        let mut msg = MSG::default();
        while !task.is_finished() {
            unsafe {
                let read = GetMessageW(&mut msg, hwnd, 0, 0);
                if read <= 0 {
                    view.cancel.store(true, Ordering::Release);
                    if read == 0 {
                        PostQuitMessage(msg.wParam as i32);
                    }
                    break;
                }
                if msg.message == WM_KEYDOWN && msg.wParam == VK_ESCAPE as usize {
                    SendMessageW(hwnd, WM_CLOSE, 0, 0);
                } else if IsDialogMessageW(hwnd, &msg) == 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }
        let Ok((next, outcome)) = task.join() else {
            break Err(failed.to_owned());
        };
        if view.cancel.load(Ordering::Acquire) {
            break Ok(false);
        }
        let Err(error) = outcome else {
            break Ok(true);
        };
        if !ask_retry(hwnd, &error, failed) {
            break Ok(false);
        }
        *view.progress.lock().unwrap_or_else(|e| e.into_inner()) = None;
        worker = next;
    };
    unsafe {
        KillTimer(hwnd, 17);
        DestroyWindow(hwnd);
    }
    result
}

#[cfg(test)]
#[test]
#[ignore = "hidden Win32 setup window with synthetic progress and retry decisions"]
fn hidden_setup_retry_cancel_and_message_loop() {
    use std::time::Duration;
    const MARKER: u32 = WM_APP + 67;
    for close in [false, true] {
        let first = AtomicBool::new(true);
        let mut setup: HWND = null_mut();
        let worker = move |cancel: &AtomicBool, report: &mut dyn FnMut(Progress)| {
            if first.swap(false, Ordering::Relaxed) {
                return Err("synthetic interruption".to_owned());
            }
            report(Progress {
                label: "sample".into(),
                done: 100,
                total: 200,
                speed: 20.0,
            });
            if close {
                let start = Instant::now();
                while !cancel.load(Ordering::Acquire) && start.elapsed() < Duration::from_secs(3) {
                    thread::sleep(Duration::from_millis(10));
                }
                assert!(
                    cancel.load(Ordering::Acquire),
                    "WM_CLOSE did not reach worker"
                );
            } else {
                thread::sleep(Duration::from_millis(150));
            }
            Ok(())
        };
        // Exercise the actual HWND and message pump. Simulate the modal choice
        // so this test cannot open a dialog or require desktop interaction.
        let result = run_with(Language::English, worker, false, |hwnd, error, _| unsafe {
            assert_eq!(error, "synthetic interruption");
            assert!(setup.is_null());
            setup = hwnd;
            assert_ne!(IsWindow(hwnd), 0);
            assert_eq!(IsWindowVisible(hwnd), 0);
            assert_ne!(PostMessageW(null_mut(), MARKER, 0, 0), 0);
            if close {
                assert_ne!(PostMessageW(hwnd, WM_CLOSE, 0, 0), 0);
            }
            true
        })
        .unwrap();
        assert_eq!(result, !close);
        unsafe {
            assert!(!setup.is_null() && IsWindow(setup) == 0);
            let mut msg = MSG::default();
            assert_eq!(
                PeekMessageW(&mut msg, null_mut(), WM_QUIT, WM_QUIT, PM_NOREMOVE),
                0
            );
            assert_ne!(
                PeekMessageW(&mut msg, null_mut(), MARKER, MARKER, PM_REMOVE),
                0
            );
            assert_eq!(msg.message, MARKER, "main loop lost its pending message");
        }
    }
}
