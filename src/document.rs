use crate::model::{Mode, Model};
use std::ops::Range;
use windows::Win32::UI::Controls::RichEdit::*;
use windows_sys::Win32::{
    Foundation::{HWND, POINT},
    UI::{
        Controls::{EM_REPLACESEL, EM_SCROLLCARET, EM_SETMARGINS, EM_SETREADONLY},
        WindowsAndMessaging::*,
    },
};

const ACCENTS: [u32; 6] = [0xb9bdff, 0x82ddc8, 0xffbc95, 0xf2b5cf, 0x99d3ff, 0xd2b4ff];
pub const BACK: u32 = 0x191a21;
pub fn rgb(hex: u32) -> u32 {
    ((hex & 0xff) << 16) | (hex & 0xff00) | ((hex >> 16) & 0xff)
}
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Name,
    Time,
    Action,
    Body,
    Source,
}
struct Span {
    pos: Range<usize>,
    kind: Kind,
    index: usize,
    color: u32,
    font: i32,
}
#[derive(Default)]
pub struct Document {
    // RichEdit measures offsets in UTF-16 code units and uses one CR per paragraph.
    units: Vec<u16>,
    spans: Vec<Span>,
    ids: Vec<String>,
    rows: Vec<Range<usize>>,
    font: i32,
    actions: Vec<Option<&'static str>>,
    pub channel: String,
}
impl Document {
    pub fn new(model: &Model) -> Self {
        let mut doc = Self {
            channel: model.channel.clone(),
            font: model.prefs.font,
            ..Default::default()
        };
        let font = model.prefs.font;
        for (i, row) in model.rows.iter().enumerate() {
            if i > 0 {
                doc.units.push(13)
            }
            let start = doc.units.len();
            let who = if row.msg.author.is_empty() {
                "Discord"
            } else {
                &row.msg.author
            };
            let color = ACCENTS[who
                .bytes()
                .fold(0usize, |n, v| n.wrapping_mul(31).wrapping_add(v as usize))
                % ACCENTS.len()];
            doc.ids.push(row.msg.id.clone());
            doc.add(i, Kind::Name, who, color, 14);
            if !row.msg.time.is_empty() {
                doc.pad();
                doc.add(i, Kind::Time, &row.msg.time, 0xa1a7bb, 12);
            }
            let action = row.action(model.prefs.mode, model.prefs.ui_language);
            doc.actions
                .push((!action.is_empty() && !row.translating()).then_some(action));
            if !action.is_empty() {
                doc.pad();
                doc.add(
                    i,
                    Kind::Action,
                    action,
                    if row.result.as_ref().is_some_and(Result::is_err) {
                        0xffb78c
                    } else {
                        0xb4bcff
                    },
                    12,
                );
            }
            doc.units.push(13);
            let mode = row.display(model.prefs.mode);
            let main = if mode == Mode::Original {
                &row.msg.body
            } else {
                row.translated().unwrap_or(&row.msg.body)
            };
            doc.add(i, Kind::Body, main, 0xf2f3fa, font);
            if mode == Mode::Both && main != row.msg.body {
                doc.units.push(13);
                doc.add(i, Kind::Source, &row.msg.body, 0xb0b7cc, font - 1);
            }
            doc.rows.push(start..doc.units.len());
        }
        doc
    }
    fn pad(&mut self) {
        self.units.extend([32; 4]);
    }
    fn add(&mut self, index: usize, kind: Kind, text: &str, color: u32, font: i32) {
        let start = self.units.len();
        if text.contains(['\r', '\n', '\0']) {
            self.units.extend(
                text.replace("\r\n", "\r")
                    .replace('\n', "\r")
                    .replace('\0', "�")
                    .encode_utf16(),
            );
        } else {
            self.units.extend(text.encode_utf16());
        }
        let pos = start..self.units.len();
        if !pos.is_empty() {
            self.spans.push(Span {
                pos,
                kind,
                index,
                color,
                font,
            });
        }
    }
    pub fn len(&self) -> usize {
        self.units.len()
    }
    pub fn index_at(&self, cp: usize) -> Option<usize> {
        self.spans
            .iter()
            .rev()
            .find(|s| s.pos.start <= cp)
            .map(|s| s.index)
    }
    pub fn action_at(&self, cp: usize) -> Option<usize> {
        self.spans
            .iter()
            .find(|s| {
                s.kind == Kind::Action && s.pos.contains(&cp) && self.actions[s.index].is_some()
            })
            .map(|s| s.index)
    }
    pub fn action(&self, i: usize) -> Option<(&str, &str)> {
        Some((self.ids.get(i)?, self.actions.get(i).copied().flatten()?))
    }
    // Localized links change UTF-16 offsets. Only carry a selection across
    // when the visible message text and metadata are otherwise identical.
    pub fn remap_selection(&self, previous: &Self, sel: Range<usize>) -> Option<Range<usize>> {
        if sel.is_empty()
            || sel.end > previous.len()
            || self.channel != previous.channel
            || self.ids != previous.ids
            || self.spans.len() != previous.spans.len()
        {
            return None;
        }
        let mut mapped = sel.clone();
        for (new, old) in self.spans.iter().zip(&previous.spans) {
            if new.kind != old.kind || new.index != old.index {
                return None;
            }
            if old.kind == Kind::Action {
                for (cp, to) in [(sel.start, &mut mapped.start), (sel.end, &mut mapped.end)] {
                    if cp >= old.pos.end {
                        *to = new.pos.end + (cp - old.pos.end);
                    } else if cp >= old.pos.start {
                        *to = new.pos.start + (cp - old.pos.start).min(new.pos.len());
                    }
                }
            } else if self.units[new.pos.clone()] != previous.units[old.pos.clone()] {
                return None;
            }
        }
        Some(mapped)
    }
    pub fn paragraph(&self, cp: usize) -> Range<usize> {
        self.spans
            .iter()
            .find(|s| s.pos.contains(&cp) && matches!(s.kind, Kind::Body | Kind::Source))
            .or_else(|| {
                self.spans
                    .iter()
                    .find(|s| s.kind == Kind::Body && Some(s.index) == self.index_at(cp))
            })
            .map(|s| s.pos.clone())
            .unwrap_or(0..0)
    }
    // Intersect with individual text runs. Buttons are never part of copied text.
    pub fn extract(&self, sel: Range<usize>, metadata: bool) -> String {
        let mut lines = Vec::new();
        let mut header = String::new();
        let mut last = None;
        let only_header = !self.spans.iter().any(|s| {
            matches!(s.kind, Kind::Body | Kind::Source)
                && s.pos.start < sel.end
                && sel.start < s.pos.end
        });
        for span in &self.spans {
            if last != Some(span.index) && !header.is_empty() {
                lines.push(std::mem::take(&mut header))
            }
            last = Some(span.index);
            let from = sel.start.max(span.pos.start);
            let to = sel.end.min(span.pos.end);
            if from >= to {
                continue;
            }
            let text = String::from_utf16_lossy(&self.units[from..to]).replace('\r', "\r\n");
            match span.kind {
                Kind::Body | Kind::Source => {
                    if !header.is_empty() {
                        lines.push(std::mem::take(&mut header))
                    }
                    lines.push(text)
                }
                Kind::Time | Kind::Name if metadata || only_header => {
                    if !header.is_empty() {
                        header.push_str("  ")
                    }
                    header.push_str(&text)
                }
                _ => {}
            }
        }
        if !header.is_empty() {
            lines.push(header)
        }
        lines.join("\r\n")
    }
    // Each row starts on its own paragraph. Replacing only the changed rows
    // leaves the rest of the native control's shaping and formatting intact.
    fn changed_range(&self, old: &Self) -> Option<(Range<usize>, Range<usize>)> {
        if self.channel != old.channel || self.ids != old.ids || self.font != old.font {
            return None;
        }
        let differs =
            |&i: &usize| self.units[self.rows[i].clone()] != old.units[old.rows[i].clone()];
        let mut changed = (0..self.rows.len()).filter(differs);
        let Some(first) = changed.next() else {
            return Some((0..0, 0..0));
        };
        let last = changed.next_back().unwrap_or(first);
        Some((
            old.rows[first].start..old.rows[last].end,
            self.rows[first].start..self.rows[last].end,
        ))
    }
    pub unsafe fn render(&self, hwnd: HWND, reset: bool, margin: i32, previous: Option<&Self>) {
        let patch = previous
            .filter(|_| !reset)
            .and_then(|old| self.changed_range(old));
        if patch.as_ref().is_some_and(|(_, new)| new.is_empty()) {
            return;
        }
        let mut scroll = POINT::default();
        SendMessageW(
            hwnd,
            EM_GETSCROLLPOS,
            0,
            (&mut scroll as *mut POINT) as isize,
        );
        let mut bar = SCROLLINFO {
            cbSize: size_of::<SCROLLINFO>() as u32,
            fMask: SIF_ALL,
            ..Default::default()
        };
        GetScrollInfo(hwnd, SB_VERT, &mut bar);
        let follow = reset || bar.nPos + bar.nPage as i32 >= bar.nMax - 12;
        SendMessageW(hwnd, WM_SETREDRAW, 0, 0);
        let dirty = if let Some((old, new)) = patch {
            let mut text = self.units[new.clone()].to_vec();
            text.push(0);
            select(hwnd, old);
            SendMessageW(hwnd, EM_SETREADONLY, 0, 0);
            SendMessageW(hwnd, EM_REPLACESEL, 0, text.as_ptr() as isize);
            SendMessageW(hwnd, EM_SETREADONLY, 1, 0);
            new
        } else {
            let mut text = self.units.clone();
            text.push(0);
            SendMessageW(hwnd, WM_SETTEXT, 0, text.as_ptr() as isize);
            SendMessageW(
                hwnd,
                EM_SETMARGINS,
                (EC_LEFTMARGIN | EC_RIGHTMARGIN) as usize,
                (margin | (margin << 16)) as isize,
            );
            0..self.len()
        };
        let mut fmt = CHARFORMATW {
            cbSize: size_of::<CHARFORMATW>() as u32,
            dwMask: CFM_BOLD | CFM_FACE | CFM_SIZE | CFM_COLOR | CFM_UNDERLINE,
            ..Default::default()
        };
        for (slot, c) in fmt
            .szFaceName
            .iter_mut()
            .zip("Microsoft JhengHei UI".encode_utf16())
        {
            *slot = c;
        }
        let mut para = PARAFORMAT2::default();
        para.Base.cbSize = size_of::<PARAFORMAT2>() as u32;
        para.Base.dwMask = PFM_SPACEBEFORE | PFM_SPACEAFTER | PFM_STARTINDENT | PFM_LINESPACING;
        para.bLineSpacingRule = 5;
        para.dyLineSpacing = 23;
        for run in self.spans.iter().filter(|s| dirty.contains(&s.pos.start)) {
            select(hwnd, run.pos.clone());
            fmt.dwEffects = match run.kind {
                Kind::Name => CFE_BOLD,
                Kind::Action if self.actions[run.index].is_some() => CFE_UNDERLINE,
                _ => CFE_EFFECTS(0),
            };
            fmt.crTextColor.0 = rgb(run.color);
            fmt.yHeight = run.font * 15;
            SendMessageW(
                hwnd,
                EM_SETCHARFORMAT,
                SCF_SELECTION as usize,
                (&fmt as *const CHARFORMATW) as isize,
            );
            if matches!(run.kind, Kind::Name | Kind::Body | Kind::Source) {
                para.Base.dxStartIndent = if run.kind == Kind::Source { 180 } else { 0 };
                para.dySpaceBefore = if run.kind == Kind::Name { 160 } else { 30 };
                para.dySpaceAfter = if run.kind == Kind::Name { 30 } else { 55 };
                SendMessageW(
                    hwnd,
                    EM_SETPARAFORMAT,
                    0,
                    (&para as *const PARAFORMAT2) as isize,
                );
            }
        }
        let end = if follow { self.len() } else { 0 };
        select(hwnd, end..end);
        if follow {
            SendMessageW(hwnd, EM_SCROLLCARET, 0, 0);
            SendMessageW(hwnd, WM_VSCROLL, SB_BOTTOM as usize, 0);
        } else {
            SendMessageW(hwnd, EM_SETSCROLLPOS, 0, (&scroll as *const POINT) as isize);
        }
        SendMessageW(hwnd, WM_SETREDRAW, 1, 0);
        windows_sys::Win32::Graphics::Gdi::InvalidateRect(hwnd, std::ptr::null(), 1);
    }
}
pub unsafe fn select(hwnd: HWND, sel: Range<usize>) {
    let range = CHARRANGE {
        cpMin: sel.start as i32,
        cpMax: sel.end as i32,
    };
    SendMessageW(hwnd, EM_EXSETSEL, 0, (&range as *const CHARRANGE) as isize);
}
pub unsafe fn selection(hwnd: HWND) -> Range<usize> {
    let mut range = CHARRANGE::default();
    SendMessageW(
        hwnd,
        EM_EXGETSEL,
        0,
        (&mut range as *mut CHARRANGE) as isize,
    );
    range.cpMin.max(0) as usize..range.cpMax.max(0) as usize
}
// EM_CHARFROMPOS and EM_POSFROMCHAR have a separate POINTL ABI on RichEdit.
pub unsafe fn at_point(hwnd: HWND, p: POINT) -> usize {
    let mut pos =
        SendMessageW(hwnd, WM_USER + 39, 0, (&p as *const POINT) as isize).max(0) as usize;
    let a = point(hwnd, pos);
    let b = point(hwnd, pos + 1);
    if a.y == b.y && b.x > a.x && p.x > (a.x + b.x) / 2 {
        pos += 1
    }
    pos
}
pub unsafe fn point(hwnd: HWND, pos: usize) -> POINT {
    let mut p = POINT::default();
    SendMessageW(
        hwnd,
        WM_USER + 38,
        (&mut p as *mut POINT) as usize,
        pos as isize,
    );
    p
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::language::Language;
    #[test]
    fn localized_actions_keep_clipboard_text_and_busy_state() {
        let mut app = Model::new(true);
        app.rows[1].result = None;
        app.rows[1].wanted = true;
        let base = Document::new(&app);
        let expected = base.extract(0..base.len(), true);
        for (ui, label) in [
            (Language::TraditionalChinese, "顯示原文"),
            (Language::Japanese, "原文を表示"),
            (Language::English, "Show original"),
            (Language::Spanish, "Mostrar original"),
            (Language::Korean, "원문 보기"),
        ] {
            app.prefs.ui_language = ui;
            let doc = Document::new(&app);
            let mut links = doc.spans.iter().filter(|s| s.kind == Kind::Action);
            let link = links.next().unwrap();
            let busy = links.next().unwrap();
            assert_eq!(doc.action(0), Some(("0", label)));
            assert_eq!(doc.action_at(link.pos.start), Some(0));
            assert_eq!(doc.action(1), None);
            assert_eq!(doc.action_at(busy.pos.start), None);
            assert!(!doc.extract(0..doc.len(), true).contains(label));
            assert_eq!(doc.extract(0..doc.len(), true), expected);
            assert_eq!(doc.extract(link.pos.clone(), false), "");
        }
    }
    #[test]
    fn selection_survives_link_length_changes_across_messages() {
        let mut app = Model::new(true);
        app.rows[0].result = Some(Ok("甲🦊中\n第二行".into()));
        app.flip("1");
        let base = Document::new(&app);
        let mut bodies = base.spans.iter().filter(|s| s.kind == Kind::Body);
        let start = bodies.next().unwrap().pos.start + 1;
        let end = bodies.nth(1).unwrap().pos.start + 4;
        let expected = base.extract(start..end, true);
        for ui in Language::ALL {
            app.prefs.ui_language = ui;
            let doc = Document::new(&app);
            let mapped = doc.remap_selection(&base, start..end).unwrap();
            assert_eq!(doc.extract(mapped.clone(), true), expected);
            assert_eq!(base.remap_selection(&doc, mapped), Some(start..end));
        }
        app.rows[1].result = Some(Ok("changed".into()));
        assert_eq!(Document::new(&app).remap_selection(&base, start..end), None);
    }
    #[test]
    fn cross_row_clipboard() {
        let mut app = Model::new(true);
        app.rows[0].result = Some(Ok("甲🦊中\n第二行".into()));
        let doc = Document::new(&app);
        let body: Vec<_> = doc.spans.iter().filter(|s| s.kind == Kind::Body).collect();
        let sel = body[0].pos.start + 1..body[2].pos.start + 4;
        assert_eq!(
            doc.extract(sel.clone(), false),
            "🦊中\r\n第二行\r\n我們明天在咖啡廳玩嗎？\r\n大家明天"
        );
        assert!(doc.extract(sel, true).contains("Haru  20:31"));
        assert!(!doc.extract(0..doc.len(), true).contains("顯示原文"));
        app.prefs.mode = Mode::Both;
        let doc = Document::new(&app);
        assert_eq!(doc.extract(0..doc.len(),false),"甲🦊中\r\n第二行\r\n¡Hola! ¿Cómo estás?\r\n我們明天在咖啡廳玩嗎？\r\n¿Jugamos mañana en el café?\r\n大家明天見！\r\n¡Adiós! Nos vemos mañana.\r\n那就晚上八點見吧！\r\n¡Nos vemos a las ocho de la noche!");
    }
}
