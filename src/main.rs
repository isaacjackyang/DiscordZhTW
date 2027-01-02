#![windows_subsystem = "windows"]
#[cfg(test)]
mod checks;
mod chrome;
mod composer;
mod device_menu;
mod document;
mod engine;
mod error_text;
mod kanji;
mod language;
mod model;
mod monitor;
mod reader;
mod segments;
mod setup;
mod telemetry;
mod translate;
#[cfg(test)]
mod ui_checks;

use chrome::{invalidate, Action, Layout};
use document::{at_point, point, rgb, select, selection, Document};
use language::Language;
use model::Model;
use std::{
    cell::RefCell,
    path::PathBuf,
    ptr::{null, null_mut},
    time::{Duration, Instant},
};
use windows::Win32::UI::Controls::RichEdit::{
    EM_AUTOURLDETECT, EM_EXLIMITTEXT, EM_SETBKGNDCOLOR, EM_SETUNDOLIMIT, ES_NOOLEDRAGDROP,
};
use windows_sys::{
    core::w,
    Win32::{
        Foundation::*,
        Graphics::{Dwm::*, Gdi::*},
        System::{DataExchange::*, LibraryLoader::*, Memory::*},
        UI::{
            Controls::SetWindowTheme,
            Input::KeyboardAndMouse::*,
            Shell::{DefSubclassProc, SetWindowSubclass},
            WindowsAndMessaging::*,
        },
    },
};

pub fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain([0]).collect()
}
fn xy(l: isize) -> POINT {
    POINT {
        x: l as i16 as i32,
        y: (l >> 16) as i16 as i32,
    }
}
struct App {
    hwnd: HWND,
    edit: HWND,
    composer: composer::Composer,
    last_focus: HWND,
    model: Model,
    inventory: device_menu::Inventory,
    monitor: monitor::Monitor,
    doc: Document,
    sample_out: Option<PathBuf>,
    hover: Option<Action>,
    drag: Option<(usize, POINT)>,
    pressed: Option<usize>,
    pending: bool,
    copied: bool,
    holding: bool,
    notice: Option<(&'static str, Instant)>,
}

unsafe fn language_menu(action: Action, prefs: &model::Prefs) -> Option<HMENU> {
    let ui = prefs.ui_language;
    let interface = action == Action::UiLanguage;
    let (heading, current) = if interface {
        (ui.ui_label(), ui)
    } else if action == Action::DraftTarget {
        (ui.target_label(true), prefs.draft_target)
    } else {
        (ui.target_label(false), prefs.target)
    };
    let menu = CreatePopupMenu();
    if menu.is_null() {
        return None;
    }
    AppendMenuW(menu, MF_GRAYED, 0, wide(heading).as_ptr());
    AppendMenuW(menu, MF_SEPARATOR, 0, null());
    for (index, lang) in Language::ALL.into_iter().enumerate() {
        let flags = if current == lang { MF_CHECKED } else { 0 };
        let label = lang.menu_option(ui, interface);
        AppendMenuW(menu, flags, index + 1, wide(&label).as_ptr());
    }
    Some(menu)
}

unsafe fn choose_language(hwnd: HWND, action: Action, prefs: &model::Prefs) -> Option<Language> {
    let mut point = Layout::get(hwnd).menu_anchor(action)?;
    ClientToScreen(hwnd, &mut point);
    let menu = language_menu(action, prefs)?;
    let picked = TrackPopupMenu(
        menu,
        TPM_RETURNCMD | TPM_RIGHTALIGN,
        point.x,
        point.y,
        0,
        hwnd,
        null(),
    );
    DestroyMenu(menu);
    Language::ALL
        .get((picked as usize).checked_sub(1)?)
        .copied()
}

thread_local! { static UI:RefCell<Option<App>>=const {RefCell::new(None)}; }
// Synchronous Win32 calls can issue nested notifications. Only the UI thread
// owns the document. Never alias mutable window state from a reentrant callback.
fn access<T>(f: impl FnOnce(&mut App) -> T) -> Option<T> {
    UI.with(|slot| slot.try_borrow_mut().ok()?.as_mut().map(f))
}
impl App {
    unsafe fn redraw(&mut self, reset: bool) {
        let next = Document::new(&self.model);
        self.render_document(next, reset);
    }
    unsafe fn render_document(&mut self, next: Document, reset: bool) {
        next.render(
            self.edit,
            reset,
            Layout::get(self.hwnd).px(18),
            Some(&self.doc),
        );
        self.doc = next;
        if self.doc.len() == 0 {
            ShowWindow(self.edit, SW_HIDE);
        } else if IsWindowVisible(self.edit) == 0 {
            ShowWindow(self.edit, SW_SHOWNOACTIVATE);
        }
        self.pending = false;
        self.holding = false;
        self.copied = false;
        invalidate(self.hwnd);
    }
    unsafe fn set_ui_language(&mut self, ui: Language) {
        if self.model.prefs.ui_language == ui {
            return;
        }
        self.model.prefs.ui_language = ui;
        self.notice = None;
        SetWindowTextW(self.hwnd, wide(ui.title()).as_ptr());
        // Only UI labels change. Keep jobs, the cache and the selected message text.
        let next = Document::new(&self.model);
        let selected = selection(self.edit);
        if selected.is_empty() {
            self.render_document(next, false);
        } else if let Some(mapped) = next.remap_selection(&self.doc, selected) {
            let copied = self.copied;
            self.render_document(next, false);
            select(self.edit, mapped);
            self.copied = copied;
            self.holding = !copied;
        } else {
            // Pending message changes must not replace text while it is selected.
            self.pending = true;
            invalidate(self.hwnd);
        }
        self.save();
    }
    unsafe fn save(&mut self) {
        if self.model.sample {
            return;
        }
        let mut r = RECT::default();
        if !self.hwnd.is_null()
            && IsIconic(self.hwnd) == 0
            && IsZoomed(self.hwnd) == 0
            && GetWindowRect(self.hwnd, &mut r) != 0
        {
            self.model.prefs.bounds = Some([r.left, r.top, r.right - r.left, r.bottom - r.top]);
        }
        if !self.model.prefs.save() {
            self.tell(self.model.prefs.ui_language.pick(
                "無法儲存偏好設定",
                "設定を保存できません",
                "Couldn't save settings",
                "No se pudo guardar la configuración",
                "설정을 저장할 수 없습니다",
            ));
        }
    }
    unsafe fn tell(&mut self, s: &'static str) {
        self.notice = Some((s, Instant::now() + Duration::from_secs(2)));
        invalidate(self.hwnd);
    }
    unsafe fn act(&mut self, action: Action) {
        let old_count = self.model.active_gpus.len();
        let mut redraw = true;
        match action {
            Action::Auto => self.model.toggle(),
            Action::Device | Action::GpuCard(_) => {
                let Some((choice, ids)) = self.inventory.choose(self.hwnd, &self.model, action)
                else {
                    return;
                };
                self.model.set_device(choice, ids);
                // Keep the native editor and selection intact during the change.
                redraw = false;
                self.notice = None;
            }
            Action::UiLanguage | Action::Target | Action::DraftTarget => {
                let Some(target) = choose_language(self.hwnd, action, &self.model.prefs) else {
                    return;
                };
                if action == Action::UiLanguage {
                    self.set_ui_language(target);
                    return;
                }
                if action == Action::DraftTarget {
                    if self.model.prefs.draft_target != target {
                        self.model.set_draft_target(target);
                        self.composer.refresh(&self.model);
                        self.save();
                        invalidate(self.hwnd);
                    }
                    return;
                }
                if self.model.prefs.target == target {
                    return;
                }
                self.model.set_target(target);
            }
            Action::DraftToggle => {
                self.toggle_draft();
                redraw = false;
            }
            Action::DraftClear => return self.clear_draft(),
            Action::DraftCopy => return self.copy_draft(),
            Action::Display(mode) => {
                self.model.prefs.mode = mode;
                for row in &mut self.model.rows {
                    row.view = None;
                }
            }
            Action::Up => self.model.prefs.font = (self.model.prefs.font + 1).min(24),
            Action::Down => self.model.prefs.font = (self.model.prefs.font - 1).max(13),
            Action::Pin => {
                self.model.prefs.pin = !self.model.prefs.pin;
                redraw = false;
            }
            Action::Latest => {
                if self.pending {
                    self.redraw(true);
                }
                let cp = self.doc.len();
                select(self.edit, cp..cp);
                SendMessageW(self.edit, WM_VSCROLL, SB_BOTTOM as usize, 0);
                redraw = false;
            }
        }
        self.update_stats(old_count);
        if matches!(action, Action::Up | Action::Down) {
            self.place();
        }
        if redraw {
            self.redraw(false);
        }
        self.save();
        invalidate(self.hwnd);
    }
    unsafe fn update_stats(&mut self, old_count: usize) {
        if IsIconic(self.hwnd) != 0 {
            self.monitor.update(&[]);
            return;
        }
        let count = self.model.active_gpus.len();
        let changed = self.monitor.update(&self.model.active_gpus);
        if old_count != count {
            self.place();
        } else if changed {
            Layout::get(self.hwnd).invalidate_stats(self.hwnd, count);
        }
    }
    unsafe fn flip(&mut self, i: usize) {
        if let Some((id, _)) = self.doc.action(i) {
            self.model.flip(id);
            self.redraw(false);
        }
    }
    unsafe fn tick(&mut self) {
        let old_count = self.model.active_gpus.len();
        let messages_changed = self.model.poll();
        self.composer.tick(&mut self.model);
        if messages_changed {
            self.pending = true;
        }
        if self.model.refresh_device_mode() || messages_changed {
            invalidate(self.hwnd);
        }
        self.update_stats(old_count);
        let changed_room = self.doc.channel != self.model.channel;
        let holding = self.drag.is_some()
            || self.pressed.is_some()
            || (!selection(self.edit).is_empty() && !self.copied);
        if self.holding != holding {
            self.holding = holding;
            invalidate(self.hwnd)
        }
        if self.pending && (!holding || changed_room) {
            if changed_room {
                self.drag = None;
                self.pressed = None;
                KillTimer(self.edit, 9);
                if GetCapture() == self.edit {
                    ReleaseCapture();
                }
            }
            self.redraw(changed_room)
        }
        if self.notice.is_some_and(|(_, end)| end <= Instant::now()) {
            self.notice = None;
            invalidate(self.hwnd);
        }
        if self.model.sample {
            return;
        }
        let fg = GetForegroundWindow();
        let above = self.model.prefs.pin
            || fg == self.hwnd
            || (!fg.is_null() && fg as isize == self.model.discord);
        if (GetWindowLongW(self.hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST != 0) != above {
            SetWindowPos(
                self.hwnd,
                if above { HWND_TOPMOST } else { HWND_NOTOPMOST },
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
        }
    }
    unsafe fn copy(&mut self, range: std::ops::Range<usize>, metadata: bool) {
        let ui = self.model.prefs.ui_language;
        let text = self.doc.extract(range, metadata);
        if text.is_empty() {
            self.tell(ui.pick(
                "請先選取訊息文字",
                "テキストを選択してください",
                "Select some text first",
                "Primero selecciona texto",
                "먼저 텍스트를 선택하세요",
            ));
            return;
        }
        if self.copy_text(&text) {
            self.copied = true;
        }
    }
    unsafe fn copy_text(&mut self, text: &str) -> bool {
        let ui = self.model.prefs.ui_language;
        let ok = match &self.sample_out {
            Some(out) => std::fs::write(out, text).is_ok(),
            None => clipboard(self.hwnd, text),
        };
        if ok {
            self.tell(ui.pick(
                "已複製到剪貼簿",
                "コピーしました",
                "Copied to clipboard",
                "Texto copiado",
                "클립보드에 복사됨",
            ));
        } else {
            self.tell(ui.pick(
                "剪貼簿忙碌，請再試一次",
                "コピーできません。再試行してください",
                "Clipboard busy. Try again.",
                "Portapapeles ocupado. Inténtalo de nuevo.",
                "클립보드 사용 중. 다시 시도하세요.",
            ));
        }
        ok
    }
    unsafe fn extend(&mut self, p: POINT) {
        if let Some((anchor, _)) = self.drag {
            self.drag = Some((anchor, p));
            let mut r = RECT::default();
            GetClientRect(self.edit, &mut r);
            let clipped = POINT {
                x: p.x.clamp(0, (r.right - 1).max(0)),
                y: p.y.clamp(0, (r.bottom - 1).max(0)),
            };
            let end = at_point(self.edit, clipped).min(self.doc.len());
            select(self.edit, anchor.min(end)..anchor.max(end));
        }
    }
    unsafe fn autoscroll(&mut self) {
        if let Some((_, p)) = self.drag {
            let mut r = RECT::default();
            GetClientRect(self.edit, &mut r);
            if p.y < 0 || p.y >= r.bottom {
                SendMessageW(
                    self.edit,
                    WM_VSCROLL,
                    if p.y < 0 { SB_LINEUP } else { SB_LINEDOWN } as usize,
                    0,
                );
                self.extend(p);
            }
        }
    }
    unsafe fn menu(&mut self, mut screen: POINT) {
        let sel = selection(self.edit);
        if screen.x == -1 && screen.y == -1 {
            screen = point(self.edit, sel.start);
            ClientToScreen(self.edit, &mut screen);
        }
        let mut p = screen;
        ScreenToClient(self.edit, &mut p);
        let cp = at_point(self.edit, p);
        let menu = CreatePopupMenu();
        let disabled = if sel.is_empty() { MF_GRAYED } else { 0 };
        let ui = self.model.prefs.ui_language;
        for (flags, id, label) in [
            (
                disabled,
                1,
                ui.pick(
                    "複製\tCtrl+C",
                    "コピー\tCtrl+C",
                    "Copy\tCtrl+C",
                    "Copiar\tCtrl+C",
                    "복사\tCtrl+C",
                ),
            ),
            (
                disabled,
                2,
                ui.pick(
                    "連同作者與時間複製",
                    "送信者と時刻を含めてコピー",
                    "Copy with author and time",
                    "Copiar con autor y hora",
                    "작성자 및 시간과 함께 복사",
                ),
            ),
            (
                0,
                3,
                ui.pick(
                    "複製整段",
                    "段落をコピー",
                    "Copy paragraph",
                    "Copiar párrafo",
                    "문단 복사",
                ),
            ),
            (
                0,
                4,
                ui.pick(
                    "全選\tCtrl+A",
                    "すべて選択\tCtrl+A",
                    "Select all\tCtrl+A",
                    "Seleccionar todo\tCtrl+A",
                    "모두 선택\tCtrl+A",
                ),
            ),
        ] {
            AppendMenuW(menu, flags, id, wide(label).as_ptr());
        }
        let index = self.doc.index_at(cp);
        if let Some((_, label)) = index.and_then(|i| self.doc.action(i)) {
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
            AppendMenuW(menu, 0, 5, wide(label).as_ptr());
        }
        let choice = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            screen.x,
            screen.y,
            0,
            self.hwnd,
            null(),
        );
        DestroyMenu(menu);
        match choice {
            1 | 2 => self.copy(sel, choice == 2),
            3 => self.copy(self.doc.paragraph(cp), false),
            4 => {
                self.copied = false;
                select(self.edit, 0..self.doc.len());
            }
            5 => {
                if let Some(i) = index {
                    self.flip(i)
                }
            }
            _ => {}
        }
    }
}

// Transfer ownership to Windows only after the complete Unicode payload is ready.
unsafe fn clipboard(hwnd: HWND, text: &str) -> bool {
    let buf = wide(text);
    let memory = GlobalAlloc(GMEM_MOVEABLE, buf.len() * 2);
    if memory.is_null() {
        return false;
    }
    let dest = GlobalLock(memory) as *mut u16;
    if dest.is_null() {
        GlobalFree(memory);
        return false;
    }
    std::ptr::copy_nonoverlapping(buf.as_ptr(), dest, buf.len());
    GlobalUnlock(memory);
    if OpenClipboard(hwnd) == 0 {
        GlobalFree(memory);
        return false;
    }
    let ok = EmptyClipboard() != 0 && !SetClipboardData(13, memory).is_null();
    CloseClipboard();
    if !ok {
        GlobalFree(memory);
    }
    ok
}

unsafe extern "system" fn edit_proc(
    hwnd: HWND,
    msg: u32,
    wp: usize,
    lp: isize,
    _id: usize,
    _data: usize,
) -> isize {
    match msg {
        WM_COPY => {
            access(|app| app.copy(selection(hwnd), false));
            return 0;
        }
        WM_CHAR if wp == 3 || wp == 1 => return 0,
        WM_KEYDOWN => {
            let ctrl = GetKeyState(VK_CONTROL as i32) < 0;
            if ctrl && (wp == 67 || wp == VK_INSERT as usize) {
                access(|app| app.copy(selection(hwnd), false));
                return 0;
            }
            if ctrl && wp == 65 {
                access(|app| {
                    app.copied = false;
                    select(hwnd, 0..app.doc.len());
                });
                return 0;
            }
            if wp == VK_ESCAPE as usize {
                let end = selection(hwnd).end;
                select(hwnd, end..end);
                return 0;
            }
            if GetKeyState(VK_SHIFT as i32) < 0 {
                access(|app| app.copied = false);
            }
        }
        WM_CONTEXTMENU => {
            access(|app| app.menu(xy(lp)));
            return 0;
        }
        WM_RBUTTONUP => {
            let mut pt = xy(lp);
            ClientToScreen(hwnd, &mut pt);
            access(|app| app.menu(pt));
            return 0;
        }
        WM_LBUTTONDOWN => {
            access(|app| {
                if !app.model.sample {
                    SetFocus(hwnd);
                    app.last_focus = hwnd;
                }
                let p = xy(lp);
                let cp = at_point(hwnd, p).min(app.doc.len());
                app.copied = false;
                app.pressed = app.doc.action_at(cp);
                let anchor = if wp & 4 != 0 {
                    selection(hwnd).start
                } else {
                    cp
                };
                app.drag = Some((anchor, p));
                app.extend(p);
                SetCapture(hwnd);
                SetTimer(hwnd, 9, 50, None);
            });
            return 0;
        }
        WM_TIMER if wp == 9 => {
            access(|app| app.autoscroll());
            return 0;
        }
        WM_MOUSEMOVE => {
            let p = xy(lp);
            let handled = access(|app| {
                if app.drag.is_some() {
                    app.extend(p);
                    return true;
                }
                if app.doc.action_at(at_point(hwnd, p)).is_some() {
                    SetCursor(LoadCursorW(null_mut(), IDC_HAND));
                    return true;
                }
                false
            })
            .unwrap_or(false);
            if handled {
                return 0;
            }
        }
        WM_LBUTTONUP => {
            let handled = access(|app| {
                if app.drag.is_none() {
                    return false;
                }
                app.extend(xy(lp));
                app.drag = None;
                let click = app.pressed.take();
                KillTimer(hwnd, 9);
                if GetCapture() == hwnd {
                    ReleaseCapture();
                }
                if let Some(i) = click {
                    if selection(hwnd).is_empty()
                        && app.doc.action_at(at_point(hwnd, xy(lp))) == Some(i)
                    {
                        app.flip(i);
                    }
                }
                true
            })
            .unwrap_or(false);
            if handled {
                return 0;
            }
        }
        WM_CAPTURECHANGED => {
            access(|app| {
                app.drag = None;
                app.pressed = None;
            });
            KillTimer(hwnd, 9);
        }
        _ => {}
    }
    DefSubclassProc(hwnd, msg, wp, lp)
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    match msg {
        WM_ERASEBKGND => return 1,
        WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC => {
            if let Some(brush) = composer::field_color(wp as HDC, lp as HWND) {
                return brush;
            }
        }
        WM_COMMAND if lp != 0 => {
            access(|app| app.field_command(wp, lp as HWND));
            return 0;
        }
        WM_GETMINMAXINFO => {
            let limit = &mut *(lp as *mut MINMAXINFO);
            let layout = Layout::get(hwnd);
            limit.ptMinTrackSize = POINT {
                x: layout.px(378),
                y: layout.px(435),
            };
            return 0;
        }
        WM_PAINT => {
            if access(|app| {
                let notice = app.notice.map(|(s, _)| s).or_else(|| {
                    (app.holding && app.pending).then(|| {
                        app.model.prefs.ui_language.pick(
                            "選取中 · Esc 繼續更新",
                            "選択中 · Esc で再開",
                            "Selection · Esc to resume",
                            "Selección · Esc para continuar",
                            "선택 중 · Esc로 재개",
                        )
                    })
                });
                Layout::get(hwnd).paint(
                    hwnd,
                    &app.model,
                    app.monitor.readings(),
                    app.hover,
                    notice,
                    app.composer.state,
                );
            })
            .is_some()
            {
                return 0;
            }
        }
        WM_SIZE => {
            if wp != SIZE_MINIMIZED as usize {
                access(|app| {
                    app.place();
                    invalidate(hwnd);
                });
            }
            return 0;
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
                SWP_NOACTIVATE | SWP_NOZORDER,
            );
            access(|app| app.redraw(false));
            return 0;
        }
        WM_EXITSIZEMOVE => {
            access(|app| app.save());
            return 0;
        }
        WM_SETFOCUS => {
            access(|app| {
                if !app.model.sample {
                    let field = if IsWindowVisible(app.last_focus) != 0 {
                        app.last_focus
                    } else {
                        app.edit
                    };
                    SetFocus(field);
                }
            });
            return 0;
        }
        model::DATA_READY | WM_TIMER if msg == model::DATA_READY || wp == 1 => {
            access(|app| app.tick());
            return 0;
        }
        WM_MOUSEMOVE => {
            let p = xy(lp);
            let over = access(|app| {
                let over = app.hit(p);
                if over != app.hover {
                    app.hover = over;
                    if matches!(over, Some(Action::Device | Action::GpuCard(_))) {
                        app.inventory.refresh();
                    }
                    invalidate(hwnd);
                }
                over
            })
            .flatten();
            if over.is_some() {
                SetCursor(LoadCursorW(null_mut(), IDC_HAND));
            }
            let mut e = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            TrackMouseEvent(&mut e);
            return 0;
        }
        0x02a3 => {
            access(|app| {
                app.hover = None;
                invalidate(hwnd);
            });
            return 0;
        }
        WM_LBUTTONUP => {
            let p = xy(lp);
            access(|app| {
                if let Some(action) = app.hit(p) {
                    app.act(action);
                }
            });
            return 0;
        }
        WM_CLOSE => {
            access(|app| {
                app.save();
                app.model.shutdown();
            });
            DestroyWindow(hwnd);
            return 0;
        }
        WM_DESTROY => {
            KillTimer(hwnd, 1);
            PostQuitMessage(0);
            return 0;
        }
        _ => {}
    }
    DefWindowProcW(hwnd, msg, wp, lp)
}

#[derive(Debug)]
enum StartupError {
    RichEdit,
    Register,
    Window,
    Messages,
    Selection,
}

impl StartupError {
    fn message(self, ui: Language) -> &'static str {
        match self {
            Self::RichEdit => ui.pick(
                "無法載入 Windows RichEdit",
                "Windows RichEdit を読み込めません",
                "Could not load Windows RichEdit",
                "No se pudo cargar Windows RichEdit",
                "Windows RichEdit을 로드할 수 없습니다",
            ),
            Self::Register => ui.pick(
                "無法註冊視窗",
                "ウィンドウを登録できません",
                "Could not register the window",
                "No se pudo registrar la ventana",
                "창을 등록할 수 없습니다",
            ),
            Self::Window => ui.pick(
                "無法開啟翻譯視窗",
                "翻訳ウィンドウを開けません",
                "Could not open the translation window",
                "No se pudo abrir la ventana de traducción",
                "번역 창을 열 수 없습니다",
            ),
            Self::Messages => ui.pick(
                "無法開啟訊息文字區",
                "メッセージ欄を開けません",
                "Could not open the message pane",
                "No se pudo abrir el panel de mensajes",
                "메시지 영역을 열 수 없습니다",
            ),
            Self::Selection => ui.pick(
                "無法設定選取功能",
                "テキスト選択を有効にできません",
                "Could not enable text selection",
                "No se pudo habilitar la selección de texto",
                "텍스트 선택을 활성화할 수 없습니다",
            ),
        }
    }
}
unsafe fn open_window(sample_out: Option<PathBuf>) -> Result<Option<HWND>, StartupError> {
    let sample = sample_out.is_some();
    let class = if sample {
        w!("DiscordZhTW.Rust.Sample")
    } else {
        w!("DiscordZhTW.Rust.Main")
    };
    if !sample {
        let previous = FindWindowW(class, null());
        if !previous.is_null() {
            if IsIconic(previous) != 0 {
                ShowWindow(previous, SW_RESTORE);
            }
            SetForegroundWindow(previous);
            return Ok(None);
        }
    }
    if LoadLibraryW(w!("Msftedit.dll")).is_null() {
        return Err(StartupError::RichEdit);
    }
    let module = GetModuleHandleW(null());
    let wc = WNDCLASSW {
        hInstance: module,
        lpfnWndProc: Some(wnd_proc),
        lpszClassName: class,
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        hIcon: LoadIconW(module, std::ptr::without_provenance(1)),
        style: CS_VREDRAW | CS_HREDRAW,
        ..Default::default()
    };
    if RegisterClassW(&wc) == 0 {
        return Err(StartupError::Register);
    }
    let model = Model::new(sample);
    let mut work = RECT::default();
    SystemParametersInfoW(SPI_GETWORKAREA, 0, (&mut work as *mut RECT).cast(), 0);
    let fallback = [
        work.right - 454,
        work.top + 42,
        438,
        710.min(work.bottom - work.top - 46),
    ];
    let [mut x, mut y, mut width, mut height] = model.prefs.bounds.unwrap_or(fallback);
    let header = RECT {
        left: x,
        top: y,
        right: x.saturating_add(width),
        bottom: y.saturating_add(35),
    };
    if MonitorFromRect(&header, MONITOR_DEFAULTTONULL).is_null() || width > 12000 || height > 12000
    {
        [x, y, width, height] = fallback;
    }
    if sample {
        [x, y, width, height] = [-28000, -28000, 510, 660];
    }
    let ex = if sample {
        WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW
    } else {
        WS_EX_APPWINDOW
    };
    let hwnd = CreateWindowExW(
        ex,
        class,
        wide(model.prefs.ui_language.title()).as_ptr(),
        WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
        x,
        y,
        width,
        height,
        null_mut(),
        null_mut(),
        module,
        null(),
    );
    if hwnd.is_null() {
        return Err(StartupError::Window);
    }
    for (attr, value) in [(20u32, 1u32), (35, rgb(0x20212b))] {
        DwmSetWindowAttribute(hwnd, attr, (&value as *const u32).cast(), 4);
    }
    let edit = CreateWindowExW(
        0,
        w!("RICHEDIT50W"),
        w!(""),
        WS_VISIBLE
            | WS_CHILD
            | WS_VSCROLL
            | WS_TABSTOP
            | ES_NOOLEDRAGDROP
            | (ES_READONLY | ES_NOHIDESEL | ES_MULTILINE | ES_AUTOVSCROLL) as u32,
        0,
        0,
        1,
        1,
        hwnd,
        null_mut(),
        module,
        null(),
    );
    if edit.is_null() {
        return Err(StartupError::Messages);
    }
    SetWindowTheme(edit, w!("DarkMode_Explorer"), null());
    SendMessageW(edit, EM_SETBKGNDCOLOR, 0, rgb(document::BACK) as isize);
    SendMessageW(edit, EM_SETUNDOLIMIT, 0, 0);
    SendMessageW(edit, EM_AUTOURLDETECT, 0, 0);
    SendMessageW(edit, EM_EXLIMITTEXT, 0, 4_000_000);
    if SetWindowSubclass(edit, Some(edit_proc), 2, 0) == 0 {
        return Err(StartupError::Selection);
    }
    let composer = composer::Composer::create(hwnd, module).ok_or(StartupError::Messages)?;
    model.attach(hwnd as isize);
    let mut app = App {
        hwnd,
        edit,
        composer,
        last_focus: edit,
        model,
        inventory: device_menu::Inventory::new(),
        monitor: monitor::Monitor::default(),
        doc: Document::default(),
        sample_out,
        hover: None,
        drag: None,
        pressed: None,
        pending: false,
        holding: false,
        copied: false,
        notice: None,
    };
    app.place();
    app.redraw(true);
    UI.with(|ui| *ui.borrow_mut() = Some(app));
    SetTimer(hwnd, 1, 130, None);
    ShowWindow(hwnd, if sample { SW_SHOWNOACTIVATE } else { SW_SHOW });
    Ok(Some(hwnd))
}
unsafe fn launch(sample_out: Option<PathBuf>) -> Result<(), StartupError> {
    let Some(hwnd) = open_window(sample_out)? else {
        return Ok(());
    };
    let mut msg = MSG::default();
    while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
        if msg.message == WM_KEYDOWN && msg.wParam == VK_TAB as usize {
            let next =
                GetNextDlgTabItem(hwnd, GetFocus(), (GetKeyState(VK_SHIFT as i32) < 0) as i32);
            if !next.is_null() {
                SetFocus(next);
                continue;
            }
        }
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    UI.with(|slot| slot.borrow_mut().take());
    Ok(())
}
fn main() {
    let mut args = std::env::args_os().skip(1);
    let sample = if args.next().as_deref() == Some(std::ffi::OsStr::new("--sample-test")) {
        let Some(path) = args.next() else { return };
        Some(PathBuf::from(path))
    } else {
        None
    };
    let testing = sample.is_some();
    if !testing {
        match setup::prepare() {
            Ok(true) => {}
            Ok(false) => return,
            Err(error) => {
                if setup::install_only() {
                    eprintln!("{error}");
                } else {
                    let ui = model::Prefs::load().ui_language;
                    let advice = ui.pick(
                        "請關閉舊版翻譯窗後再試一次。",
                        "以前の翻訳ウィンドウを閉じて再試行してください。",
                        "Close any previous translator window and retry.",
                        "Cierra la ventana anterior del traductor e inténtalo de nuevo.",
                        "이전 번역 창을 닫고 다시 시도하세요.",
                    );
                    unsafe {
                        MessageBoxW(
                            null_mut(),
                            wide(&format!("{error}\n{advice}")).as_ptr(),
                            wide(ui.title()).as_ptr(),
                            MB_ICONERROR,
                        );
                    }
                }
                std::process::exit(1);
            }
        }
    }
    unsafe {
        if let Err(error) = launch(sample) {
            if !testing {
                let ui = model::Prefs::load().ui_language;
                MessageBoxW(
                    null_mut(),
                    wide(error.message(ui)).as_ptr(),
                    wide(ui.title()).as_ptr(),
                    MB_ICONERROR,
                );
            }
            std::process::exit(1)
        }
    }
}
