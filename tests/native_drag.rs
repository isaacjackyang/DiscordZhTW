#![cfg(windows)]

//! Exercise the real RichEdit control with only the synthetic, off-screen sample.
//! No system clipboard writes, keyboard injection or cursor movement.
use std::{
    fs,
    os::windows::process::CommandExt,
    path::PathBuf,
    process::{Child, Command},
    ptr::null_mut,
    thread::sleep,
    time::{Duration, Instant},
};
use windows_sys::{
    core::w,
    Win32::{
        Foundation::HWND,
        System::Threading::CREATE_NO_WINDOW,
        UI::{
            Controls::{EM_GETSEL, EM_POSFROMCHAR},
            WindowsAndMessaging::*,
        },
    },
};

const LEFT: usize = 1;

struct Sample {
    process: Child,
    window: HWND,
    output: PathBuf,
}

fn owned_by(hwnd: HWND, pid: u32) -> bool {
    let mut owner = 0;
    !hwnd.is_null() && unsafe { GetWindowThreadProcessId(hwnd, &mut owner) != 0 && owner == pid }
}

impl Sample {
    fn open() -> Self {
        let dir = std::env::temp_dir().join(format!("DiscordZhTW-drag-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let output = dir.join("selection.txt");
        let process = Command::new(env!("CARGO_BIN_EXE_DiscordZhTW"))
            .arg("--sample-test")
            .arg(&output)
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .unwrap();
        Self {
            process,
            window: null_mut(),
            output,
        }
    }

    fn editor(&mut self) -> (HWND, String) {
        let deadline = Instant::now() + Duration::from_secs(15);
        while Instant::now() < deadline {
            assert!(
                self.process.try_wait().unwrap().is_none(),
                "sample exited early"
            );
            let mut win = null_mut();
            loop {
                win = unsafe {
                    FindWindowExW(null_mut(), win, w!("DiscordZhTW.Rust.Sample"), null_mut())
                };
                if win.is_null() {
                    break;
                }
                if !owned_by(win, self.process.id()) {
                    continue;
                }
                self.window = win;
                let edit = unsafe { FindWindowExW(win, null_mut(), w!("RichEdit50W"), null_mut()) };
                if owned_by(edit, self.process.id()) {
                    let mut buf = [0u16; 4096];
                    let n = unsafe {
                        SendMessageW(edit, WM_GETTEXT, buf.len(), buf.as_mut_ptr() as isize)
                    };
                    // WM_GETTEXT expands each RichEdit paragraph break into CRLF;
                    // EM_POSFROMCHAR and EM_GETSEL count just one UTF-16 unit.
                    let text = String::from_utf16_lossy(&buf[..n as usize]).replace("\r\n", "\r");
                    if text.contains("大家明天見！") {
                        return (edit, text);
                    }
                }
                break;
            }
            sleep(Duration::from_millis(25));
        }
        panic!("no synthetic RichEdit sample appeared");
    }
}

impl Drop for Sample {
    fn drop(&mut self) {
        if owned_by(self.window, self.process.id()) {
            unsafe { PostMessageW(self.window, WM_CLOSE, 0, 0) };
        }
        for _ in 0..80 {
            if let Ok(Some(_)) = self.process.try_wait() {
                break;
            }
            sleep(Duration::from_millis(25));
        }
        if let Ok(None) = self.process.try_wait() {
            let _ = self.process.kill();
            let _ = self.process.wait();
        }
        let _ = fs::remove_file(&self.output);
        let _ = fs::remove_dir(self.output.parent().unwrap());
    }
}

fn position(edit: HWND, index: usize) -> isize {
    // Use the index-only form. Passing a POINT pointer across processes is invalid.
    let point = unsafe { SendMessageW(edit, EM_POSFROMCHAR, index, 0) };
    assert_ne!(point, -1, "character has no on-screen coordinates");
    let x = (point as i16) as i32;
    let y = ((point >> 16) as i16) as i32;
    assert!(x >= 0 && y >= 0, "sample must fit in viewport");
    // Hit the leading half of the glyph, away from the paragraph boundary.
    ((y + 5) << 16 | (x + 1)) as isize
}

fn selection(edit: HWND) -> (usize, usize) {
    let packed = unsafe { SendMessageW(edit, EM_GETSEL, 0, 0) } as u32;
    ((packed & 0xffff) as usize, (packed >> 16) as usize)
}

#[test]
fn copy_across_three_messages() {
    let mut sample = Sample::open();
    let (edit, text) = sample.editor();
    let offset = |needle| text.split_once(needle).unwrap().0.encode_utf16().count();
    let start = offset("你好嗎？");
    let end = offset("見！");
    let a = position(edit, start);
    let b = position(edit, end);
    let send = |msg, wp, lp| {
        assert!(owned_by(edit, sample.process.id()));
        unsafe { SendMessageW(edit, msg, wp, lp) }
    };
    send(WM_LBUTTONDOWN, LEFT, a);
    send(WM_MOUSEMOVE, LEFT, position(edit, offset("我們明天")));
    send(WM_MOUSEMOVE, LEFT, b);
    send(WM_LBUTTONUP, 0, b);
    assert_eq!(selection(edit), (start, end));
    // The sample handles WM_COPY via the normal selection formatter, routing
    // the payload to a scratch file instead of the user's clipboard.
    send(WM_COPY, 0, 0);
    let copied = fs::read_to_string(&sample.output).unwrap();
    assert_eq!(copied, "你好嗎？\r\n我們明天在咖啡廳玩嗎？\r\n大家明天");

    // Exercise the same per-message controls in both single-language modes.
    let click_action = |view: &str, label: &str, ordinal: usize| {
        let (byte, _) = view.match_indices(label).nth(ordinal).unwrap();
        let p = position(edit, view[..byte].encode_utf16().count() + 1);
        send(WM_LBUTTONDOWN, LEFT, p);
        send(WM_LBUTTONUP, 0, p);
        let mut contents = [0u16; 4096];
        let n = send(WM_GETTEXT, contents.len(), contents.as_mut_ptr() as isize);
        String::from_utf16_lossy(&contents[..n as usize]).replace("\r\n", "\r")
    };
    let check_second = |view: &str, show: &str, hide: &str, extra_line: &str| {
        let expanded = click_action(view, show, 1);
        assert_eq!(expanded.matches(hide).count(), 1);
        let second = expanded
            .split_once(hide)
            .unwrap()
            .1
            .split_once("Leo")
            .unwrap()
            .0;
        assert!(second.contains("¿Jugamos mañana en el café?"));
        assert!(second.contains("我們明天在咖啡廳玩嗎？"));
        assert_eq!(
            expanded.replace(hide, show).replace(extra_line, ""),
            view,
            "only the second message should expand"
        );
        assert_eq!(click_action(&expanded, hide, 0), view);
    };
    check_second(
        &text,
        "顯示原文",
        "收起原文",
        "\r¿Jugamos mañana en el café?",
    );

    // Switch to originals and drag backwards over Spanish accents and punctuation.
    let win = sample.window;
    let mut rect = windows_sys::Win32::Foundation::RECT::default();
    let mut buf = [0u16; 4096];
    unsafe {
        GetClientRect(win, &mut rect);
        let dpi = windows_sys::Win32::UI::HiDpi::GetDpiForWindow(win) as i32;
        let xy = ((27 * dpi / 96) << 16) | (rect.right - 45 * dpi / 96);
        SendMessageW(win, WM_LBUTTONDOWN, LEFT, xy as isize);
        SendMessageW(win, WM_LBUTTONUP, 0, xy as isize);
    }
    let n = send(WM_GETTEXT, buf.len(), buf.as_mut_ptr() as isize);
    let original = String::from_utf16_lossy(&buf[..n as usize]).replace("\r\n", "\r");
    let first = original
        .split_once("¿Cómo")
        .unwrap()
        .0
        .encode_utf16()
        .count();
    let last = original
        .split_once("Adiós")
        .unwrap()
        .0
        .encode_utf16()
        .count()
        + 5;
    send(WM_LBUTTONDOWN, LEFT, position(edit, last));
    send(WM_MOUSEMOVE, LEFT, position(edit, first));
    send(WM_LBUTTONUP, 0, position(edit, first));
    assert_eq!(selection(edit), (first, last));
    send(WM_COPY, 0, 0);
    assert_eq!(
        fs::read_to_string(&sample.output).unwrap(),
        "¿Cómo estás?\r\n¿Jugamos mañana en el café?\r\n¡Adiós"
    );

    check_second(
        &original,
        "顯示譯文",
        "收起譯文",
        "\r我們明天在咖啡廳玩嗎？",
    );
}
