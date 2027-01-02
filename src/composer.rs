use crate::{
    access,
    chrome::{invalidate, Action, DraftLayout, DraftState, Layout, FIELD_COLOR},
    document::rgb,
    model::Model,
    wide, App,
};
use std::{
    ptr::{null, null_mut},
    time::{Duration, Instant},
};
use windows_sys::{
    core::w,
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        UI::{
            Controls::{SetWindowTheme, EM_SETSEL},
            Input::KeyboardAndMouse::*,
            Shell::{DefSubclassProc, SetWindowSubclass},
            WindowsAndMessaging::*,
        },
    },
};

const INPUT: usize = 101;
const OUTPUT: usize = 102;
const PAUSE: Duration = Duration::from_millis(300);

pub struct Composer {
    input: HWND,
    output: HWND,
    font: HFONT,
    size: i32,
    composing: bool,
    due: Option<Instant>,
    pub state: DraftState,
}

impl Drop for Composer {
    fn drop(&mut self) {
        unsafe {
            DeleteObject(self.font);
        }
    }
}

impl Composer {
    pub unsafe fn create(parent: HWND, module: HINSTANCE) -> Option<Self> {
        let create = |id| {
            let style = if id == OUTPUT {
                ES_READONLY
            } else {
                ES_WANTRETURN
            };
            let edit = CreateWindowExW(
                0,
                w!("EDIT"),
                w!(""),
                WS_CHILD
                    | WS_TABSTOP
                    | WS_VSCROLL
                    | (style | ES_MULTILINE | ES_AUTOVSCROLL | ES_NOHIDESEL) as u32,
                0,
                0,
                1,
                1,
                parent,
                id as HMENU,
                module,
                null(),
            );
            if edit.is_null() || SetWindowSubclass(edit, Some(field_proc), id, 0) == 0 {
                return None;
            }
            SetWindowTheme(edit, w!("DarkMode_Explorer"), null());
            Some(edit)
        };
        Some(Self {
            input: create(INPUT)?,
            output: create(OUTPUT)?,
            font: null_mut(),
            size: 0,
            composing: false,
            due: None,
            state: DraftState::Empty,
        })
    }

    pub unsafe fn place(&mut self, panel: &DraftLayout, open: bool, size: i32) {
        if self.size != size {
            let font = CreateFontW(
                -size,
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                1,
                0,
                0,
                5,
                0,
                w!("Microsoft JhengHei UI"),
            );
            if !font.is_null() {
                for edit in [self.input, self.output] {
                    SendMessageW(edit, WM_SETFONT, font as usize, 1);
                }
                DeleteObject(self.font);
                self.font = font;
                self.size = size;
            }
        }
        for (edit, r) in [self.input, self.output].into_iter().zip(panel.editors) {
            let visible = open && (edit == self.input || self.state == DraftState::Ready);
            SetWindowPos(
                edit,
                null_mut(),
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                SWP_NOACTIVATE
                    | SWP_NOZORDER
                    | if visible {
                        SWP_SHOWWINDOW
                    } else {
                        SWP_HIDEWINDOW
                    },
            );
        }
    }

    // EN_CHANGE is synchronous. Cancel immediately, but only read the full text
    // and request a translation once typing and IME composition have paused.
    pub unsafe fn changed(&mut self, model: &mut Model) {
        model.set_draft(String::new());
        let has_text = GetWindowTextLengthW(self.input) > 0;
        self.due = has_text.then(|| Instant::now() + PAUSE);
        self.display(
            model,
            if has_text {
                DraftState::Pending
            } else {
                DraftState::Empty
            },
        );
    }

    pub unsafe fn tick(&mut self, model: &mut Model) {
        if self.composing || self.state != DraftState::Pending {
            return;
        }
        if let Some(due) = self.due {
            if Instant::now() < due {
                return;
            }
            self.due = None;
            let mut buf = vec![0u16; GetWindowTextLengthW(self.input) as usize + 1];
            let len = GetWindowTextW(self.input, buf.as_mut_ptr(), buf.len() as i32);
            let text = String::from_utf16_lossy(&buf[..len as usize]);
            if text.trim().is_empty() {
                self.display(model, DraftState::Empty);
                return;
            }
            model.set_draft(text);
        }
        if model.draft_result().is_some() {
            self.refresh(model);
        }
    }

    pub unsafe fn refresh(&mut self, model: &Model) {
        let state = match model.draft_result() {
            Some(Ok(_)) => DraftState::Ready,
            Some(Err(_)) => DraftState::Error,
            None if self.state == DraftState::Empty => DraftState::Empty,
            None => DraftState::Pending,
        };
        self.display(model, state);
    }

    unsafe fn display(&mut self, model: &Model, state: DraftState) {
        if self.state == state && state == DraftState::Pending {
            return;
        }
        if state == DraftState::Ready {
            if let Some(Ok(text)) = model.draft_result() {
                SetWindowTextW(self.output, wide(text).as_ptr());
                if model.prefs.draft_open {
                    ShowWindow(self.output, SW_SHOWNOACTIVATE);
                }
            }
        } else if self.state == DraftState::Ready {
            if GetFocus() == self.output {
                SetFocus(self.input);
            }
            ShowWindow(self.output, SW_HIDE);
            SetWindowTextW(self.output, w!(""));
        }
        self.state = state;
        invalidate(GetParent(self.input));
    }
}

impl App {
    pub(crate) unsafe fn place(&mut self) {
        let layout = Layout::get(self.hwnd);
        let open = self.model.prefs.draft_open;
        let panel = layout.draft(open);
        layout.place(self.edit, self.model.active_gpus.len(), &panel);
        self.composer
            .place(&panel, open, layout.px(self.model.prefs.font));
    }

    pub(crate) unsafe fn hit(&self, p: POINT) -> Option<Action> {
        let layout = Layout::get(self.hwnd);
        layout
            .hit(p.x, p.y, self.model.active_gpus.len())
            .or_else(|| layout.draft(self.model.prefs.draft_open).hit(p.x, p.y))
    }

    pub(crate) unsafe fn toggle_draft(&mut self) {
        let open = !self.model.prefs.draft_open;
        self.model.prefs.draft_open = open;
        self.place();
        if !self.model.sample {
            self.last_focus = if open { self.composer.input } else { self.edit };
            SetFocus(self.last_focus);
        }
    }

    pub(crate) unsafe fn clear_draft(&mut self) {
        SetWindowTextW(self.composer.input, w!(""));
        self.composer.changed(&mut self.model);
        if self.model.prefs.draft_open && !self.model.sample {
            self.last_focus = self.composer.input;
            SetFocus(self.last_focus);
        }
    }

    pub(crate) unsafe fn copy_draft(&mut self) {
        match self.model.draft_result() {
            Some(Ok(text)) => {
                self.copy_text(&text.clone());
            }
            Some(Err(_)) => {
                self.model.retry_draft();
                self.composer.refresh(&self.model);
            }
            None if self.composer.state == DraftState::Pending => {
                self.tell(self.model.prefs.ui_language.pick(
                    "譯文尚未完成，未複製",
                    "翻訳中のためコピーできません",
                    "Still translating. Nothing copied.",
                    "Traduciendo. No se ha copiado nada.",
                    "번역 중이라 복사되지 않았습니다",
                ));
            }
            None => {}
        }
    }

    pub(crate) unsafe fn field_command(&mut self, wp: usize, field: HWND) {
        let event = (wp >> 16) as u32;
        if event == EN_CHANGE && field == self.composer.input {
            self.composer.changed(&mut self.model);
        }
        if event == EN_SETFOCUS {
            self.last_focus = field;
        }
    }
}

// These messages also arrive during synchronous SetWindowTextW calls, while
// the parent state is borrowed. Only the control ID and DC are needed here.
pub unsafe fn field_color(dc: HDC, field: HWND) -> Option<isize> {
    let ink = match GetDlgCtrlID(field) as usize {
        INPUT => 0xf1f2fc,
        OUTPUT => 0xbbf5e1,
        _ => return None,
    };
    SetTextColor(dc, rgb(ink));
    SetBkColor(dc, rgb(FIELD_COLOR));
    SetDCBrushColor(dc, rgb(FIELD_COLOR));
    Some(GetStockObject(DC_BRUSH) as isize)
}

unsafe extern "system" fn field_proc(
    hwnd: HWND,
    msg: u32,
    wp: usize,
    lp: isize,
    id: usize,
    _: usize,
) -> isize {
    match msg {
        WM_IME_STARTCOMPOSITION if id == INPUT => {
            access(|app| {
                app.composer.composing = true;
                app.composer.changed(&mut app.model);
            });
        }
        WM_IME_ENDCOMPOSITION | WM_SETTEXT if id == INPUT => {
            let result = DefSubclassProc(hwnd, msg, wp, lp);
            // Multiline EDIT does not issue EN_CHANGE for WM_SETTEXT.
            access(|app| {
                app.composer.composing = false;
                app.composer.changed(&mut app.model);
            });
            return result;
        }
        WM_KEYDOWN if GetKeyState(VK_CONTROL as i32) < 0 => {
            if wp == VK_RETURN as usize {
                access(|app| app.copy_draft());
                return 0;
            }
            if wp == 65 {
                SendMessageW(hwnd, EM_SETSEL, 0, -1);
                return 0;
            }
        }
        WM_CHAR if wp == 1 || wp == 10 => return 0,
        _ => {}
    }
    DefSubclassProc(hwnd, msg, wp, lp)
}
