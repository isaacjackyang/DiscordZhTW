mod draft;
use crate::{
    device_menu::short_name,
    document::{rgb, BACK},
    engine::{DeviceChoice, DeviceMode, GpuInfo},
    language::Language,
    model::{Mode, Model},
    telemetry::Reading,
    wide,
};
pub use draft::{DraftLayout, DraftState, FIELD_COLOR};
use std::ptr::null;
use windows_sys::{
    core::w,
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        UI::{HiDpi::GetDpiForWindow, WindowsAndMessaging::*},
    },
};

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum Action {
    Auto,
    Display(Mode),
    Pin,
    Down,
    Up,
    Latest,
    UiLanguage,
    Target,
    DraftToggle,
    DraftTarget,
    DraftClear,
    DraftCopy,
    Device,
    GpuCard(usize),
}

pub struct Layout {
    pub dpi: i32,
    pub width: i32,
    pub height: i32,
}

const CARD_MARGIN: i32 = 12;
const CARD_GAP: i32 = 10;
const CARD_HEIGHT: i32 = 34;

fn readings_for<'a>(gpu: &GpuInfo, data: &'a [Reading]) -> Option<&'a Reading> {
    data.iter().find(|r| r.uuid == gpu.uuid)
}

fn memory_label(used: Option<u64>, total: Option<u64>) -> (String, Option<u32>) {
    match (used, total) {
        (Some(used), Some(total)) if total > 0 && used <= total => (
            format!(
                "{:.2} / {:.2} GiB",
                used as f64 / 1024.0,
                total as f64 / 1024.0
            ),
            Some((used * 100 / total) as u32),
        ),
        _ => ("— / — GiB".into(), None),
    }
}

impl Layout {
    pub unsafe fn get(hwnd: HWND) -> Self {
        let mut r = RECT::default();
        GetClientRect(hwnd, &mut r);
        let dpi = GetDpiForWindow(hwnd).max(96) as i32;
        Self {
            dpi,
            width: r.right * 96 / dpi,
            height: r.bottom * 96 / dpi,
        }
    }
    pub fn px(&self, n: i32) -> i32 {
        (n * self.dpi + 48) / 96
    }
    pub(crate) fn rect(&self, x: i32, y: i32, w: i32, h: i32) -> RECT {
        RECT {
            left: self.px(x),
            top: self.px(y),
            right: self.px(x + w),
            bottom: self.px(y + h),
        }
    }
    pub(crate) fn stats_top(&self) -> i32 {
        if self.width < 600 {
            124
        } else {
            88
        }
    }
    fn edit_top(&self, count: usize) -> i32 {
        if count == 0 {
            return self.stats_top();
        }
        let (_, top, _) = self.stats_item(count, count - 1);
        top + CARD_HEIGHT + 6
    }
    pub(crate) fn stats_area(&self, count: usize) -> RECT {
        self.rect(
            0,
            self.stats_top(),
            self.width,
            self.edit_top(count) - self.stats_top(),
        )
    }
    fn stats_item(&self, count: usize, i: usize) -> (i32, i32, i32) {
        let available = self.width - 2 * CARD_MARGIN;
        let y = self.stats_top() + 4;
        if count == 2 && self.width >= 700 {
            let first = (available - CARD_GAP) / 2;
            let offset = if i == 0 { 0 } else { first + CARD_GAP };
            let width = if i == 0 { first } else { available - offset };
            (CARD_MARGIN + offset, y, width)
        } else {
            (CARD_MARGIN, y + i as i32 * (CARD_HEIGHT + 5), available)
        }
    }
    fn card_rect(&self, count: usize, i: usize) -> RECT {
        let (x, y, w) = self.stats_item(count, i);
        self.rect(x, y, w, CARD_HEIGHT)
    }
    pub fn device_anchor(&self, action: Action, count: usize) -> Option<POINT> {
        if let Action::GpuCard(i) = action {
            if i >= count {
                return None;
            }
            let card = self.card_rect(count, i);
            return Some(POINT {
                x: card.right,
                y: card.bottom,
            });
        }
        self.menu_anchor(action)
    }
    pub unsafe fn invalidate_stats(&self, hwnd: HWND, count: usize) {
        if count != 0 {
            InvalidateRect(hwnd, &self.stats_area(count), 0);
        }
    }
    pub unsafe fn place(&self, edit: HWND, count: usize, draft: &DraftLayout) {
        let top = self.px(self.edit_top(count));
        MoveWindow(
            edit,
            0,
            top,
            self.px(self.width),
            (draft.top - top).max(1),
            1,
        );
    }
    pub(crate) unsafe fn paint_stats(
        &self,
        dc: HDC,
        cards: &[GpuInfo],
        readings: &[Reading],
        hover: Option<Action>,
        ui: Language,
    ) {
        if cards.is_empty() {
            return;
        }
        self.shape(dc, self.stats_area(cards.len()), BACK, 0);
        let h = CARD_HEIGHT;
        for (i, gpu) in cards.iter().enumerate() {
            let (x, y, w) = self.stats_item(cards.len(), i);
            let over = hover == Some(Action::GpuCard(i));
            self.shape(
                dc,
                self.card_rect(cards.len(), i),
                if over { 0x797bdd } else { 0x3b4054 },
                8,
            );
            self.shape(
                dc,
                self.rect(x + 1, y + 1, w - 2, h - 2),
                if over { 0x2d3144 } else { 0x242734 },
                7,
            );
            let tight = w < 368;
            let compact = w < 476;
            let badge_width = if tight { 24 } else { 52 };
            let badge = self.rect(x + 7, y + 7, badge_width, 20);
            let number = if tight {
                format!("#{}", gpu.index)
            } else {
                format!("GPU {}", gpu.index)
            };
            let title_x = x + 7 + badge_width + 7;
            let end = x + w - if tight { 16 } else { 23 };
            // Reserve the numeric columns at their maximum length so changing
            // usage or memory readings never move the other fields.
            let memory_width = if compact { 109 } else { 118 };
            let memory_x = end - memory_width;
            let usage_start = title_x + if compact { 82 } else { (w / 4).clamp(97, 170) };
            let extra = memory_x - usage_start - if compact { 92 } else { 143 };
            let vram_x = memory_x - 44 - extra.max(0) / 2;
            let usage_end = vram_x - if tight { 6 } else { 12 };
            self.shape(dc, badge, 0x1b4340, 5);
            self.text(dc, badge, &number, 0x90f0cd, 12, 700, DT_CENTER);
            self.text(
                dc,
                self.rect(
                    title_x,
                    y,
                    (usage_start - title_x).min(usage_end - title_x - 38),
                    h,
                ),
                short_name(&gpu.name),
                0xf2f4ff,
                if compact { 12 } else { 13 },
                700,
                DT_LEFT,
            );
            self.text(
                dc,
                self.rect(end, y, x + w - end - 2, h),
                "▾",
                if over { 0xffffff } else { 0xc3c8dd },
                14,
                600,
                DT_CENTER,
            );
            let data = readings_for(gpu, readings);
            let usage = data.and_then(|r| r.usage).filter(|u| *u <= 100);
            let gpu_value = usage.map_or_else(|| "—".to_owned(), |u| format!("{u}%"));
            let (vram, percent) = memory_label(
                data.and_then(|r| r.used_mib),
                data.and_then(|r| r.total_mib),
            );
            let vram = if compact {
                vram.replace(" / ", "/")
            } else {
                vram
            };
            for (start, stop, label, value, value_w, level, color) in [
                (
                    usage_start,
                    usage_end,
                    if compact {
                        ""
                    } else {
                        ui.pick("使用率", "使用率", "Usage", "Uso", "사용률")
                    },
                    gpu_value,
                    38,
                    usage,
                    0x74dfbb,
                ),
                (vram_x, end, "VRAM", vram, memory_width, percent, 0xb3abff),
            ] {
                if !label.is_empty() {
                    self.text(
                        dc,
                        self.rect(start, y, 44, h),
                        label,
                        0xb9bfd5,
                        12,
                        600,
                        DT_LEFT,
                    );
                }
                self.text(
                    dc,
                    self.rect(stop - value_w, y, value_w, h),
                    &value,
                    if level.is_some() { color } else { 0xb9bfd5 },
                    12,
                    600,
                    DT_RIGHT,
                );
                let track_x = start + if label.is_empty() { 3 } else { 48 };
                let track_width = stop - value_w - 5 - track_x;
                if track_width < 20 {
                    continue;
                }
                let track = self.rect(track_x, y + (h - 4) / 2, track_width, 4);
                self.shape(dc, track, 0x42475d, 2);
                if let Some(n) = level.filter(|n| *n > 0) {
                    let pixels = (((track.right - track.left) * n as i32 + 50) / 100).max(1);
                    self.shape(
                        dc,
                        RECT {
                            right: track.left + pixels,
                            ..track
                        },
                        color,
                        1,
                    );
                }
            }
        }
    }
    fn compact_tabs(&self) -> bool {
        self.width < 516
    }
    fn target_width(&self) -> i32 {
        if self.width < 600 {
            (self.width - 32) / 2
        } else {
            ((self.width - 264) / 2).min(228)
        }
    }
    fn controls(&self) -> [(Action, RECT); 12] {
        use Action::*;
        let w = self.width;
        let y = self.height - 36;
        let [translated, both, original] = if self.compact_tabs() {
            [54, 56, 66]
        } else {
            [94, 66, 72]
        };
        let tabs = w - 15 - original - both - translated;
        let ui_end = tabs - 10;
        let ui_width = if ui_end >= 410 {
            174
        } else if ui_end >= 218 {
            110
        } else {
            42
        };
        let ui_x = ui_end - ui_width;
        let target_width = self.target_width();
        let target_y = self.stats_top() - 30;
        [
            (Auto, self.rect(12, 10, (ui_x - 18).min(222), 36)),
            (UiLanguage, self.rect(ui_x, 12, ui_width, 30)),
            (
                Display(Mode::Translation),
                self.rect(tabs, 12, translated, 30),
            ),
            (
                Display(Mode::Both),
                self.rect(tabs + translated, 12, both, 30),
            ),
            (
                Display(Mode::Original),
                self.rect(w - 15 - original, 12, original, 30),
            ),
            (Device, self.room_line().1),
            (
                Target,
                self.rect(w - 20 - 2 * target_width, target_y, target_width, 27),
            ),
            (
                DraftTarget,
                self.rect(w - 12 - target_width, target_y, target_width, 27),
            ),
            (Latest, self.rect(w - 198, y, 60, 29)),
            (Pin, self.rect(w - 136, y, 48, 29)),
            (Down, self.rect(w - 86, y, 36, 29)),
            (Up, self.rect(w - 48, y, 36, 29)),
        ]
    }
    fn room_line(&self) -> (RECT, RECT, RECT) {
        let badge_x = if self.width < 600 {
            self.width - 98
        } else {
            self.width - 114 - 2 * self.target_width()
        };
        let count_width = if badge_x < 200 { 44 } else { 87 };
        let count_x = badge_x - 10 - count_width;
        (
            self.rect(18, 56, count_x - 26, 31),
            self.rect(badge_x, 58, 86, 27),
            self.rect(count_x, 56, count_width, 31),
        )
    }
    pub fn menu_anchor(&self, action: Action) -> Option<POINT> {
        self.controls()
            .into_iter()
            .find(|c| c.0 == action)
            .map(|(_, r)| POINT {
                x: r.right,
                y: r.bottom,
            })
    }
    pub fn hit(&self, x: i32, y: i32, count: usize) -> Option<Action> {
        for i in 0..count {
            let r = self.card_rect(count, i);
            if x >= r.left && x < r.right && y >= r.top && y < r.bottom {
                return Some(Action::GpuCard(i));
            }
        }
        self.controls()
            .iter()
            .find(|(_, r)| x >= r.left && x < r.right && y >= r.top && y < r.bottom)
            .map(|c| c.0)
    }
    pub(crate) unsafe fn shape(&self, dc: HDC, r: RECT, color: u32, radius: i32) {
        let brush = CreateSolidBrush(rgb(color));
        if radius == 0 {
            FillRect(dc, &r, brush);
        } else {
            let pen = SelectObject(dc, GetStockObject(NULL_PEN));
            let prev = SelectObject(dc, brush);
            let d = self.px(radius * 2);
            RoundRect(dc, r.left, r.top, r.right, r.bottom, d, d);
            SelectObject(dc, prev);
            SelectObject(dc, pen);
        }
        DeleteObject(brush);
    }
    // Keep the language selector recognizable when there is only room for an icon.
    unsafe fn interface_button(&self, dc: HDC, r: RECT, ui: Language, ink: u32) {
        let icon_only = r.right - r.left < self.px(60);
        let label = if r.right - r.left >= self.px(150) {
            ui.ui_label()
        } else {
            ui.pick("介面語言", "表示言語", "UI", "Idioma", "언어")
        };
        let x = r.left + self.px(17);
        let y = (r.top + r.bottom) / 2;
        let radius = self.px(7);
        let half = self.px(3);
        let pen = CreatePen(PS_SOLID, self.px(1), rgb(ink));
        let old_pen = SelectObject(dc, pen);
        let old_brush = SelectObject(dc, GetStockObject(NULL_BRUSH));
        for rx in [radius, half] {
            Ellipse(dc, x - rx, y - radius, x + rx + 1, y + radius + 1);
        }
        MoveToEx(dc, x - radius, y, std::ptr::null_mut());
        LineTo(dc, x + radius, y);
        SelectObject(dc, old_brush);
        SelectObject(dc, old_pen);
        DeleteObject(pen);
        let arrow = RECT {
            left: r.right - self.px(if icon_only { 17 } else { 22 }),
            right: r.right - self.px(3),
            ..r
        };
        if !icon_only {
            let text = RECT {
                left: x + self.px(11),
                right: arrow.left,
                ..r
            };
            self.text(dc, text, label, ink, 13, 600, DT_CENTER);
        }
        self.text(dc, arrow, "▾", ink, 13, 600, DT_CENTER);
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) unsafe fn text(
        &self,
        dc: HDC,
        mut r: RECT,
        value: &str,
        color: u32,
        size: i32,
        weight: i32,
        alignment: u32,
    ) {
        let font = CreateFontW(
            -self.px(size),
            0,
            0,
            0,
            weight,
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
        let prev = SelectObject(dc, font);
        SetTextColor(dc, rgb(color));
        let chars = wide(value);
        let flags = if alignment & DT_WORDBREAK != 0 {
            // Localized notices may need a second line in the existing footer.
            let mut measure = r;
            let height = DrawTextW(
                dc,
                chars.as_ptr(),
                -1,
                &mut measure,
                alignment | DT_CALCRECT | DT_NOPREFIX,
            );
            r.top += ((r.bottom - r.top - height) / 2).max(0);
            alignment | DT_EDITCONTROL
        } else {
            alignment | DT_SINGLELINE | DT_VCENTER
        };
        DrawTextW(
            dc,
            chars.as_ptr(),
            -1,
            &mut r,
            flags | DT_NOPREFIX | DT_END_ELLIPSIS,
        );
        SelectObject(dc, prev);
        DeleteObject(font);
    }
    pub unsafe fn paint(
        &self,
        hwnd: HWND,
        model: &Model,
        readings: &[Reading],
        hover: Option<Action>,
        notice: Option<&str>,
        draft: DraftState,
    ) {
        let mut paint = PAINTSTRUCT::default();
        let target = BeginPaint(hwnd, &mut paint);
        let (w, h) = (self.width, self.height);
        if w < 1 || h < 1 {
            EndPaint(hwnd, &paint);
            return;
        }
        let area = self.stats_area(model.active_gpus.len());
        let strip_only = !model.active_gpus.is_empty()
            && paint.rcPaint.top >= area.top
            && paint.rcPaint.bottom <= area.bottom;
        let dc = CreateCompatibleDC(target);
        let height = if strip_only {
            area.bottom - area.top
        } else {
            self.px(h + 1)
        };
        let bmp = CreateCompatibleBitmap(target, self.px(w + 1), height);
        let old = SelectObject(dc, bmp);
        SetBkMode(dc, TRANSPARENT as i32);
        if strip_only {
            // A sensor update does not need a full window bitmap or RichEdit redraw.
            SetViewportOrgEx(dc, 0, -area.top, std::ptr::null_mut());
            self.paint_stats(
                dc,
                &model.active_gpus,
                readings,
                hover,
                model.prefs.ui_language,
            );
            BitBlt(
                target, 0, area.top, area.right, height, dc, 0, area.top, SRCCOPY,
            );
            SelectObject(dc, old);
            DeleteObject(bmp);
            DeleteDC(dc);
            EndPaint(hwnd, &paint);
            return;
        }
        self.paint_contents(dc, model, readings, hover, notice, draft);
        BitBlt(
            target,
            0,
            0,
            self.px(w + 1),
            self.px(h + 1),
            dc,
            0,
            0,
            SRCCOPY,
        );
        SelectObject(dc, old);
        DeleteObject(bmp);
        DeleteDC(dc);
        EndPaint(hwnd, &paint);
    }
    pub(crate) unsafe fn paint_contents(
        &self,
        dc: HDC,
        model: &Model,
        readings: &[Reading],
        hover: Option<Action>,
        notice: Option<&str>,
        draft: DraftState,
    ) {
        let (w, h) = (self.width, self.height);
        let ui = model.prefs.ui_language;
        self.shape(dc, self.rect(0, 0, w + 2, h + 2), 0x20212b, 0);
        self.shape(dc, self.rect(0, 55, w + 2, h - 97), BACK, 0);
        self.shape(dc, self.rect(0, 54, w + 2, 1), 0x343645, 0);
        self.shape(dc, self.rect(0, h - 42, w + 2, 1), 0x343645, 0);
        let controls = self.controls();
        let (_, first) = controls
            .iter()
            .find(|(a, _)| *a == Action::Display(Mode::Translation))
            .unwrap();
        let tabs = RECT {
            left: first.left - self.px(3),
            right: self.px(w - 12),
            top: self.px(9),
            bottom: self.px(45),
        };
        self.shape(dc, tabs, 0x14151c, 9);
        let white = 0xf5f6ff;
        let muted = 0xb5bacf;
        let on = model.prefs.auto;
        self.shape(
            dc,
            self.rect(17, 17, 38, 21),
            if on { 0x7776fe } else { 0x626574 },
            11,
        );
        self.shape(
            dc,
            self.rect(if on { 37 } else { 20 }, 20, 15, 15),
            white,
            8,
        );
        let compact = self.target_width() < 220;
        let target = model.prefs.target.target_button(ui, compact, false);
        let reply = model.prefs.draft_target.target_button(ui, compact, true);
        let auto_label = ui.pick(
            "自動翻譯",
            "自動翻訳",
            "Auto-translate",
            "Traducción automática",
            "자동 번역",
        );
        for (action, rect) in controls {
            if action == Action::Device {
                let (label, foreground, background) = match model.device_mode {
                    DeviceMode::Standby => {
                        let label = match model.device_choice {
                            DeviceChoice::Auto => ui.pick("自動", "自動", "Auto", "Auto", "자동"),
                            DeviceChoice::Cpu => "CPU",
                            DeviceChoice::SingleGpu => {
                                ui.pick("單 GPU", "GPU ×1", "1 GPU", "1 GPU", "GPU 1개")
                            }
                            DeviceChoice::DualGpu => {
                                ui.pick("雙 GPU", "GPU ×2", "2 GPUs", "2 GPU", "GPU 2개")
                            }
                        };
                        (label, 0xc1c7db, 0x303342)
                    }
                    DeviceMode::Cpu => ("CPU", 0xd1c6ff, 0x383153),
                    DeviceMode::Gpu => ("GPU", 0x87ecc9, 0x1a3d38),
                    DeviceMode::DualGpu => ("GPU ×2", 0x87ecc9, 0x1a3d38),
                    DeviceMode::Mixed => ("CPU+GPU", 0xa6d9ff, 0x253e55),
                };
                let over = hover == Some(action);
                self.shape(dc, rect, if over { 0x434863 } else { background }, 6);
                let ink = if over { white } else { foreground };
                self.text(dc, rect, &format!("{label} ▾"), ink, 12, 700, DT_CENTER);
                continue;
            }
            if action == Action::Auto {
                let text = RECT {
                    left: self.px(62),
                    ..rect
                };
                let required = match ui {
                    Language::English => 112,
                    Language::Spanish => 168,
                    _ => 60,
                };
                let label = if text.right - text.left >= self.px(required) {
                    auto_label
                } else {
                    ui.pick("自動", "自動", "Auto", "Auto", "자동")
                };
                self.text(
                    dc,
                    text,
                    label,
                    if hover == Some(action) {
                        0xbebeff
                    } else {
                        white
                    },
                    14,
                    700,
                    DT_LEFT,
                );
                continue;
            }
            let active = matches!(action,Action::Display(mode) if mode==model.prefs.mode)
                || (action == Action::Pin && model.prefs.pin);
            if active
                || hover == Some(action)
                || matches!(
                    action,
                    Action::Target | Action::DraftTarget | Action::UiLanguage
                )
            {
                self.shape(
                    dc,
                    rect,
                    if active {
                        0x5658c9
                    } else if hover == Some(action) {
                        0x383b52
                    } else if action == Action::DraftTarget {
                        0x1b3b39
                    } else if action == Action::Target {
                        0x33324f
                    } else {
                        0x292c3b
                    },
                    6,
                );
            }
            let ink = if active || hover == Some(action) {
                white
            } else if action == Action::DraftTarget {
                0x90f0cd
            } else if action == Action::Target {
                0xd2ceff
            } else {
                muted
            };
            let label = match action {
                Action::UiLanguage => {
                    self.interface_button(dc, rect, ui, ink);
                    continue;
                }
                Action::Target => target.as_str(),
                Action::DraftTarget => reply.as_str(),
                Action::Display(Mode::Translation) if self.compact_tabs() => {
                    ui.pick("譯文", "訳文", "Target", "Trad.", "번역")
                }
                Action::Display(Mode::Translation) => {
                    ui.pick("譯文", "訳文", "Translation", "Traducción", "번역")
                }
                Action::Display(Mode::Both) => ui.pick("雙語", "両方", "Both", "Ambos", "둘 다"),
                Action::Display(Mode::Original) => {
                    ui.pick("原文", "原文", "Original", "Original", "원문")
                }
                Action::Latest => ui.pick("↓ 最新", "↓ 最新", "Latest", "↓ Final", "↓ 최신"),
                Action::Pin => ui.pick("置頂", "固定", "Pin", "Fijar", "고정"),
                Action::Down => "A−",
                Action::Up => "A+",
                _ => continue,
            };
            self.text(dc, rect, label, ink, 13, 600, DT_CENTER);
        }
        let room = if model.room.is_empty() {
            "Discord"
        } else {
            &model.room
        };
        let (room_rect, _, count_rect) = self.room_line();
        self.text(dc, room_rect, room, 0xd5d9ea, 14, 700, DT_LEFT);
        let count = model.rows.len();
        let count_label = match ui {
            Language::TraditionalChinese if count_rect.right - count_rect.left >= self.px(80) => {
                format!("畫面中 {count} 則")
            }
            Language::TraditionalChinese => format!("{count} 則"),
            Language::Japanese => format!("{count} 件"),
            Language::Korean => format!("{count}개"),
            Language::English if count_rect.right - count_rect.left >= self.px(80) => {
                format!("{count} visible")
            }
            Language::Spanish
                if count_rect.right - count_rect.left >= self.px(80) && count == 1 =>
            {
                "1 visible".to_owned()
            }
            Language::Spanish if count_rect.right - count_rect.left >= self.px(80) => {
                format!("{count} visibles")
            }
            _ => count.to_string(),
        };
        self.text(dc, count_rect, &count_label, muted, 12, 400, DT_RIGHT);
        self.paint_stats(dc, &model.active_gpus, readings, hover, ui);
        let panel = self.draft(model.prefs.draft_open);
        if model.rows.is_empty() {
            let top = self.edit_top(model.active_gpus.len());
            let room = panel.top * 96 / self.dpi - top;
            let center = top + room / 2;
            let title = if model.read_error {
                ui.pick(
                    "重新連接 Discord 中",
                    "Discord に再接続中",
                    "Reconnecting to Discord",
                    "Reconectando a Discord",
                    "Discord에 다시 연결 중",
                )
            } else if model.discord == 0 {
                ui.pick(
                    "等待 Discord",
                    "Discord を待機中",
                    "Waiting for Discord",
                    "Esperando a Discord",
                    "Discord 대기 중",
                )
            } else if model.room.is_empty() {
                ui.pick(
                    "Discord 已最小化",
                    "Discord は最小化されています",
                    "Discord is minimized",
                    "Discord está minimizado",
                    "Discord가 최소화되었습니다",
                )
            } else {
                ui.pick(
                    "尚無可翻譯的訊息",
                    "翻訳するメッセージがありません",
                    "No messages to translate",
                    "No hay mensajes para traducir",
                    "번역할 메시지가 없습니다",
                )
            };
            self.text(
                dc,
                self.rect(15, center - if room >= 72 { 32 } else { 17 }, w - 30, 34),
                title,
                white,
                17,
                700,
                DT_CENTER,
            );
            if room >= 72 {
                self.text(
                    dc,
                    self.rect(15, center + 3, w - 30, 28),
                    ui.pick(
                        "在 Discord 開啟聊天室，即可自動顯示訊息。",
                        "Discord でチャットを開くと、ここに表示されます。",
                        "Open a Discord chat to see messages here.",
                        "Abre un chat de Discord para ver los mensajes.",
                        "Discord에서 채팅을 열면 메시지가 표시됩니다.",
                    ),
                    muted,
                    13,
                    400,
                    DT_CENTER,
                );
            }
        }
        self.paint_draft(dc, &panel, model, draft, hover);
        let hint = match hover {
            Some(Action::DraftTarget) => Some(ui.target_label(true)),
            Some(Action::DraftCopy) if draft == DraftState::Ready => Some(ui.pick(
                "複製譯文 · Ctrl+Enter",
                "翻訳をコピー · Ctrl+Enter",
                "Copy translation · Ctrl+Enter",
                "Copiar traducción · Ctrl+Enter",
                "번역 복사 · Ctrl+Enter",
            )),
            Some(Action::UiLanguage) => Some(ui.ui_label()),
            Some(Action::Target) => Some(ui.target_label(false)),
            Some(Action::Auto) => Some(auto_label),
            _ => None,
        };
        let light = if notice.is_some() {
            0xaaaaff
        } else if on && !model.rows.is_empty() {
            0x65dcb3
        } else {
            0x9c9faf
        };
        self.shape(dc, self.rect(17, h - 25, 8, 8), light, 4);
        self.text(
            dc,
            self.rect(34, h - 41, w - 237, 40),
            notice.or(hint).unwrap_or(&model.status()),
            muted,
            12,
            400,
            DT_LEFT | DT_WORDBREAK,
        );
    }
}
pub unsafe fn invalidate(hwnd: HWND) {
    InvalidateRect(hwnd, null(), 0);
}

#[test]
fn gpu_strip_uses_the_right_card_and_reports_unknown_memory() {
    let card = GpuInfo {
        uuid: "GPU-b".into(),
        ..Default::default()
    };
    let data = [
        Reading {
            uuid: "GPU-a".into(),
            usage: Some(90),
            ..Default::default()
        },
        Reading {
            uuid: "GPU-b".into(),
            usage: Some(0),
            ..Default::default()
        },
    ];
    assert_eq!(readings_for(&card, &data).unwrap().usage, Some(0));
    assert!(readings_for(&card, &data[..1]).is_none());
    assert_eq!(
        memory_label(Some(0), Some(16384)),
        ("0.00 / 16.00 GiB".into(), Some(0))
    );
    assert_eq!(
        memory_label(Some(3584), Some(14336)),
        ("3.50 / 14.00 GiB".into(), Some(25))
    );
    for (used, total) in [
        (Some(100), Some(0)),
        (None, Some(16384)),
        (Some(1025), Some(1024)),
    ] {
        assert_eq!(memory_label(used, total), ("— / — GiB".into(), None));
    }
}

#[test]
fn separate_card_for_each_gpu_in_wide_narrow_and_compact_layouts() {
    for width in [350, 362, 510, 619, 620, 699, 700, 809, 810] {
        for dpi in [96, 120, 144, 192] {
            for height in [300, 650] {
                let bar = Layout { dpi, width, height };
                assert_eq!(bar.edit_top(0), bar.stats_top());
                for count in 1..=2 {
                    let area = bar.stats_area(count);
                    let stacked = count == 2 && width < 700;
                    assert_eq!(
                        area.bottom - area.top,
                        bar.px(if stacked { 83 } else { 44 })
                    );
                    assert!(area.bottom + bar.px(36) <= bar.px(height - 42));
                    assert_eq!(area.bottom, bar.px(bar.edit_top(count)));
                    for i in 0..count {
                        let rect = bar.card_rect(count, i);
                        assert!(rect.right - rect.left >= bar.px(326) - 1);
                        assert!(rect.top > area.top && rect.bottom < area.bottom);
                        let center = ((rect.left + rect.right) / 2, (rect.top + rect.bottom) / 2);
                        let action = Action::GpuCard(i);
                        assert_eq!(bar.hit(center.0, center.1, count), Some(action));
                        assert_eq!(
                            bar.hit(rect.right - 8, rect.bottom - 8, count),
                            Some(action)
                        );
                        assert_eq!(bar.hit(rect.right, center.1, count), None);
                        assert_eq!(bar.hit(center.0, center.1, 0), None);
                        let point = bar.device_anchor(action, count).unwrap();
                        assert_eq!((point.x, point.y), (rect.right, rect.bottom));
                        if i == 1 {
                            let first = bar.card_rect(count, 0);
                            if width >= 700 {
                                assert_eq!(first.top, rect.top);
                                assert!(rect.left > first.right);
                            } else {
                                assert_eq!(first.left, rect.left);
                                assert!(rect.top > first.bottom);
                            }
                        }
                    }
                    assert!(bar.device_anchor(Action::GpuCard(count), count).is_none());
                }
            }
        }
    }
}

#[test]
fn device_selector_fits_header_and_uses_whole_hit_area() {
    for dpi in [96, 120, 144, 192] {
        for width in [
            350, 362, 380, 418, 419, 439, 440, 510, 515, 516, 559, 560, 666, 667, 810,
        ] {
            let bar = Layout {
                dpi,
                width,
                height: 400,
            };
            let (room, badge, count) = bar.room_line();
            let controls = bar.controls();
            for (i, (action, r)) in controls.iter().enumerate() {
                assert!(r.left >= 0 && r.right <= bar.px(width) && r.left < r.right);
                assert_eq!(bar.hit(r.left, r.top, 0), Some(*action));
                assert_eq!(bar.hit(r.right - 1, r.bottom - 1, 2), Some(*action));
                assert!(
                    controls[..i].iter().all(|(_, other)| r.left >= other.right
                        || r.right <= other.left
                        || r.top >= other.bottom
                        || r.bottom <= other.top),
                    "overlap at {width}px and {dpi} dpi on {action:?}"
                );
            }
            let lang = bar
                .controls()
                .into_iter()
                .find(|c| c.0 == Action::Target)
                .unwrap()
                .1;
            assert!(room.right - room.left >= bar.px(60));
            assert!(room.right < count.left && count.right < badge.left);
            assert!(badge.right < lang.left || badge.bottom < lang.top);
            assert!(badge.bottom < bar.px(bar.stats_top()));
            for n in 0..=2 {
                assert_eq!(
                    bar.hit(badge.left + 1, badge.top + 1, n),
                    Some(Action::Device)
                );
                assert_eq!(
                    bar.hit(badge.right - 1, badge.bottom - 1, n),
                    Some(Action::Device)
                );
                assert_eq!(bar.hit(badge.right, badge.top, n), None);
                assert_eq!(
                    bar.hit(lang.left + 1, lang.top + 1, n),
                    Some(Action::Target)
                );
                assert_eq!(
                    bar.hit(bar.px(width - 45), bar.px(27), n),
                    Some(Action::Display(Mode::Original))
                );
                let point = bar.device_anchor(Action::Device, n).unwrap();
                assert_eq!((point.x, point.y), (badge.right, badge.bottom));
            }
        }
    }
}
