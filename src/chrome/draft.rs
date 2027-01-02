use super::*;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DraftState {
    #[default]
    Empty,
    Pending,
    Ready,
    Error,
}

pub const FIELD_COLOR: u32 = 0x151820;

pub struct DraftLayout {
    pub top: i32,
    buttons: [(Action, RECT); 3],
    fields: [RECT; 2],
    pub editors: [RECT; 2],
}

impl DraftLayout {
    pub fn hit(&self, x: i32, y: i32) -> Option<Action> {
        self.buttons
            .iter()
            .find(|(_, r)| x >= r.left && x < r.right && y >= r.top && y < r.bottom)
            .map(|(a, _)| *a)
    }
}

#[test]
fn draft_stays_between_messages_and_footer_at_each_scale() {
    for dpi in [96, 120, 144, 192] {
        for width in [350, 362, 510, 599, 600, 619, 620, 700, 910] {
            for height in [390, 459, 460, 650, 980] {
                let layout = Layout { width, height, dpi };
                let panel = layout.draft(true);
                let folded = layout.draft(false);
                assert!(layout.stats_area(2).bottom + layout.px(26) < panel.top);
                assert!(panel.top < folded.top);
                for p in [&panel, &folded] {
                    for (action, r) in p.buttons {
                        assert!(r.top > p.top && r.bottom < layout.px(height - 42));
                        assert_eq!(p.hit(r.left, r.top), Some(action));
                        assert_eq!(p.hit(r.right - 1, r.bottom - 1), Some(action));
                    }
                }
                let [input, output] = panel.editors;
                assert!(input.right < output.left || input.bottom < output.top);
                for r in panel.editors {
                    assert!(r.left > 0 && r.right <= layout.px(width));
                    assert!(r.top > panel.buttons[0].1.bottom && r.bottom < layout.px(height - 42));
                    assert!(r.bottom - r.top >= layout.px(36));
                }
            }
        }
    }
}

impl Layout {
    pub fn draft(&self, open: bool) -> DraftLayout {
        let w = self.width;
        let side_by_side = w >= 620 || self.height < 460;
        let field_h = if side_by_side {
            (self.height / 10).clamp(62, 94)
        } else {
            (self.height / 11).clamp(50, 73)
        };
        let field_w = if side_by_side { (w - 32) / 2 } else { w - 24 };
        let fields_h = if side_by_side {
            field_h
        } else {
            2 * field_h + 7
        };
        let top = self.height - 42 - if open { 51 + fields_h } else { 42 };
        let buttons = [
            (Action::DraftToggle, self.rect(12, top + 7, w - 192, 28)),
            (Action::DraftClear, self.rect(w - 174, top + 7, 62, 28)),
            (Action::DraftCopy, self.rect(w - 106, top + 7, 94, 28)),
        ];
        let fields = [
            self.rect(12, top + 42, field_w, field_h),
            if side_by_side {
                self.rect(20 + field_w, top + 42, field_w, field_h)
            } else {
                self.rect(12, top + 49 + field_h, field_w, field_h)
            },
        ];
        let editors = fields.map(|r| RECT {
            left: r.left + self.px(if field_w < 260 { 40 } else { 60 }),
            top: r.top + self.px(6),
            right: r.right - self.px(7),
            bottom: r.bottom - self.px(6),
        });
        DraftLayout {
            top: self.px(top),
            buttons,
            fields,
            editors,
        }
    }

    pub(super) unsafe fn paint_draft(
        &self,
        dc: HDC,
        panel: &DraftLayout,
        model: &Model,
        state: DraftState,
        hover: Option<Action>,
    ) {
        let ui = model.prefs.ui_language;
        let open = model.prefs.draft_open;
        let area = RECT {
            left: 0,
            top: panel.top,
            right: self.px(self.width + 1),
            bottom: self.px(self.height - 42),
        };
        self.shape(dc, area, 0x20232e, 0);
        self.shape(
            dc,
            RECT {
                bottom: area.top + self.px(1),
                ..area
            },
            0x393e50,
            0,
        );
        let title = ui.pick(
            "手動翻譯",
            "手動翻訳",
            "Translate a reply",
            "Traducir respuesta",
            "직접 번역",
        );
        let heading = format!("{}  {title}", if open { "▾" } else { "▸" });
        for (action, r) in panel.buttons {
            let over = hover == Some(action);
            if action == Action::DraftToggle {
                self.text(
                    dc,
                    r,
                    &heading,
                    if over { 0x90f0cd } else { 0xf5f6ff },
                    14,
                    700,
                    DT_LEFT,
                );
                continue;
            }
            let copy = action == Action::DraftCopy;
            let enabled = if copy {
                matches!(state, DraftState::Ready | DraftState::Error)
            } else {
                state != DraftState::Empty
            };
            let label = if !copy {
                ui.pick("清空", "クリア", "Clear", "Borrar", "지우기")
            } else if state == DraftState::Error {
                ui.pick("重試", "再試行", "Retry", "Reintentar", "다시 시도")
            } else {
                ui.pick(
                    "複製譯文",
                    "翻訳をコピー",
                    "Copy reply",
                    "Copiar",
                    "번역 복사",
                )
            };
            let (bg, ink) = if !enabled {
                (0x2a2d3b, 0x949bb1)
            } else if copy {
                (if over { 0x9df1d7 } else { 0x78debf }, 0x112b29)
            } else {
                (if over { 0x444960 } else { 0x333749 }, 0xe4e6f5)
            };
            self.shape(dc, r, bg, 6);
            self.text(dc, r, label, ink, 13, 600, DT_CENTER);
        }
        if !open {
            return;
        }
        for (i, r) in panel.fields.iter().copied().enumerate() {
            self.shape(dc, r, FIELD_COLOR, 7);
            let inner = panel.editors[i];
            let label = if i == 0 {
                ui.pick("輸入", "入力", "Input", "Texto", "입력")
            } else {
                ui.pick("譯文", "訳文", "Reply", "Trad.", "번역")
            };
            let narrow = inner.left - r.left < self.px(50);
            self.text(
                dc,
                RECT {
                    right: inner.left,
                    top: inner.top,
                    bottom: inner.top + self.px(20),
                    ..r
                },
                label,
                if i == 0 { 0xbebeff } else { 0x90f0cd },
                if narrow { 11 } else { 12 },
                600,
                DT_CENTER,
            );
        }
        let hint = match state {
            DraftState::Empty => ui.pick(
                "輸入後會自動翻譯",
                "入力すると自動翻訳されます",
                "Type to translate automatically",
                "Escribe para traducir",
                "입력하면 자동으로 번역됩니다",
            ),
            DraftState::Pending => ui.pick(
                "翻譯中…",
                "翻訳中…",
                "Translating…",
                "Traduciendo…",
                "번역 중…",
            ),
            DraftState::Error => ui.error_text(
                model
                    .draft_result()
                    .and_then(|v| v.as_ref().err())
                    .map_or("", String::as_str),
            ),
            DraftState::Ready => return,
        };
        self.text(
            dc,
            panel.editors[1],
            hint,
            if state == DraftState::Error {
                0xffb19f
            } else {
                0xabb2ca
            },
            13,
            400,
            DT_LEFT | DT_WORDBREAK,
        );
    }
}
