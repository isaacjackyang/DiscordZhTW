use std::time::{Duration, Instant};
use windows::{
    core::{Result as WinResult, BOOL, PWSTR},
    Win32::{
        Foundation::{CloseHandle, HWND, LPARAM, RECT},
        System::{
            Com::{
                CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
                COINIT_MULTITHREADED,
            },
            Threading::{
                OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
                PROCESS_QUERY_LIMITED_INFORMATION,
            },
            Variant::VARIANT,
        },
        UI::{Accessibility::*, WindowsAndMessaging::*},
    },
};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Frame {
    pub window: isize,
    pub channel: String,
    pub room: String,
    pub messages: Vec<Message>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Message {
    pub id: String,
    pub author: String,
    pub time: String,
    pub body: String,
}

// Keep COM initialized until all UI Automation handles on this MTA thread have dropped.
struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}

pub struct Reader {
    automation: IUIAutomation,
    lists: IUIAutomationCondition,
    chat_list: Option<IUIAutomationCondition>,
    rows: IUIAutomationCondition,
    cache: IUIAutomationCacheRequest,
    hint: Option<WindowHint>,
    last: Option<(String, IUIAutomationElement)>,
    switching: Option<(String, Instant)>,
    _apartment: Apartment,
}

impl Reader {
    pub fn new() -> Result<Self, String> {
        Self::initialize().map_err(|err| err.to_string())
    }

    fn initialize() -> WinResult<Self> {
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            let apartment = Apartment;
            let automation: IUIAutomation =
                CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
            let visible = automation
                .CreatePropertyCondition(UIA_IsOffscreenPropertyId, &VARIANT::from(false))?;
            let by_type = |kind: UIA_CONTROLTYPE_ID| {
                let condition = automation
                    .CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(kind.0))?;
                automation.CreateAndCondition(&condition, &visible)
            };
            let lists = by_type(UIA_ListControlTypeId)?;
            let rows = by_type(UIA_ListItemControlTypeId)?;
            // The list has no AutomationId, but Discord's changing CSS suffixes
            // share this prefix. Fall back to the generic search on older UIA.
            let chat_list = automation
                .CreatePropertyConditionEx(
                    UIA_ClassNamePropertyId,
                    &VARIANT::from("scrollerInner_"),
                    PropertyConditionFlags_MatchSubstring,
                )
                .and_then(|class| automation.CreateAndCondition(&class, &lists))
                .ok();
            // Chromium's message-content-* wrapper is only in the raw tree.
            let cache = automation.CreateCacheRequest()?;
            cache.SetTreeScope(TreeScope_Subtree)?;
            cache.SetTreeFilter(&automation.RawViewCondition()?)?;
            cache.SetAutomationElementMode(AutomationElementMode_None)?;
            for property in [
                UIA_AutomationIdPropertyId,
                UIA_ControlTypePropertyId,
                UIA_NamePropertyId,
                UIA_ClassNamePropertyId,
                UIA_IsOffscreenPropertyId,
            ] {
                cache.AddProperty(property)?;
            }
            Ok(Self {
                automation,
                lists,
                chat_list,
                rows,
                cache,
                hint: None,
                last: None,
                switching: None,
                _apartment: apartment,
            })
        }
    }

    pub fn read(&mut self) -> Result<Frame, String> {
        let frame = self.scan().map_err(|err| err.to_string())?;
        // A switch can happen during the slower UIA walk. Retry once so the UI
        // does not re-display the old channel while the user is navigating.
        if self
            .hint
            .as_ref()
            .is_some_and(|hint| !hint.matches_current())
        {
            return self.scan().map_err(|err| err.to_string());
        }
        Ok(frame)
    }

    /// Cheap wake-up signal only: do not walk the accessibility tree here.
    pub fn channel_hint_changed(&self) -> bool {
        self.switching.is_some()
            || self
                .hint
                .as_ref()
                .is_some_and(|hint| !hint.matches_current())
    }

    fn scan(&mut self) -> WinResult<Frame> {
        let previous = self.last.take();
        let old_hint = self.hint.take();
        let Some(hint) = locate()? else {
            self.switching = None;
            return Ok(Frame::default());
        };
        let hwnd = hint.hwnd;
        let window = hwnd.0 as isize;
        let minimized = hint.minimized;
        let changed = old_hint.as_ref().is_some_and(|old| {
            old.hwnd != hwnd
                || old.pid != hint.pid
                || channel_title(&old.title) != channel_title(&hint.title)
        });
        let title = channel_title(&hint.title).to_owned();
        self.hint = Some(hint);
        if minimized {
            self.switching = None;
            return Ok(Frame {
                window,
                ..Frame::default()
            });
        }
        let room = title
            .split(" | ")
            .next()
            .unwrap_or("")
            .trim_end_matches(" - Discord")
            .trim();
        let room = if room.is_empty() || room.eq_ignore_ascii_case("Discord") {
            "Discord"
        } else {
            room
        };
        if let Some((old_channel, list)) = previous {
            if changed {
                // The title can update a frame before Chromium replaces the list.
                // Discard the old handle and briefly reject results from that channel.
                self.switching = Some((old_channel, Instant::now()));
            } else if matches!(unsafe { list.CurrentIsOffscreen() }, Ok(v) if !v.as_bool()) {
                // Channel changes can invalidate the cached list between calls.
                if let Ok(Some(frame)) = self.snapshot(&list, window, room) {
                    self.last = Some((frame.channel.clone(), list));
                    return Ok(frame);
                }
            }
        }
        let root = unsafe { self.automation.ElementFromHandle(hwnd)? };
        if let Some(condition) = &self.chat_list {
            if let Ok(list) = unsafe { root.FindFirst(TreeScope_Descendants, condition) } {
                if let Ok(Some(frame)) = self.snapshot(&list, window, room) {
                    return Ok(self.accept(list, frame));
                }
            }
        }
        // During channel loading, retry the fast lookup on the next hint tick
        // instead of immediately traversing an incomplete tree twice.
        self.expire_switch();
        if self.chat_list.is_some() && self.switching.is_some() {
            return Ok(Frame {
                window,
                room: room.into(),
                ..Frame::default()
            });
        }
        let found = unsafe { root.FindAll(TreeScope_Descendants, &self.lists)? };
        let mut lists = elements(&found);
        lists.sort_by_cached_key(|list| {
            !unsafe { list.CurrentClassName() }
                .is_ok_and(|s| s.to_string().contains("scrollerInner_"))
        });
        for list in lists {
            if let Some(frame) = self.snapshot(&list, window, room)? {
                return Ok(self.accept(list, frame));
            }
        }
        self.expire_switch();
        Ok(Frame {
            window,
            room: room.into(),
            ..Frame::default()
        })
    }

    fn expire_switch(&mut self) {
        if self
            .switching
            .as_ref()
            .is_some_and(|(_, t)| t.elapsed() >= Duration::from_millis(300))
        {
            self.switching = None;
        }
    }

    fn accept(&mut self, list: IUIAutomationElement, mut frame: Frame) -> Frame {
        self.expire_switch();
        if self
            .switching
            .as_ref()
            .is_some_and(|(old, _)| *old == frame.channel)
        {
            frame.channel.clear();
            frame.messages.clear();
            return frame;
        }
        self.switching = None;
        self.last = Some((frame.channel.clone(), list));
        frame
    }

    fn snapshot(
        &self,
        list: &IUIAutomationElement,
        window: isize,
        room: &str,
    ) -> WinResult<Option<Frame>> {
        let rows = unsafe { list.FindAllBuildCache(TreeScope_Children, &self.rows, &self.cache)? };
        let mut frame = Frame {
            window,
            room: room.into(),
            ..Frame::default()
        };
        let mut author = String::new();
        for row in elements(&rows) {
            let row_id = unsafe { row.CachedAutomationId()? }.to_string();
            let Some((channel, id)) = message_id(&row_id) else {
                continue;
            };
            if frame.channel.is_empty() {
                frame.channel = channel.to_owned();
            }
            if frame.channel != channel {
                return Ok(None);
            }

            // Only read the direct message body. This leaves out reply previews,
            // embeds, forwarded cards, the input box, action buttons and attachments.
            let group = children(&row).into_iter().find(|item| unsafe {
                item.CachedControlType().ok() == Some(UIA_GroupControlTypeId)
            });
            let Some(group) = group else {
                author.clear();
                continue;
            };
            let parts = children(&group);
            let header = parts.iter().find(|item| class(item).contains("header_"));
            if header.is_some() || class(&group).contains("groupstart_") {
                author = header
                    .and_then(|h| by_id(h, &format!("message-username-{id}"), 0))
                    .and_then(|user| {
                        children(&user)
                            .into_iter()
                            .find(|x| class(x).contains("username_"))
                    })
                    .map(|x| name(&x).trim().to_owned())
                    .unwrap_or_default();
            }
            let key = format!("message-content-{id}");
            let Some(body) = parts
                .iter()
                .find(|e| has_id(e, &key) && !class(e).contains("repliedtextcontent_"))
            else {
                continue;
            };
            if unsafe { body.CachedIsOffscreen()? }.as_bool() {
                continue;
            }
            let mut text = String::new();
            append_body(body, &mut text, 0);
            let body = text.trim();
            if body.is_empty() {
                continue;
            }
            let time = by_id(
                header.unwrap_or(&group),
                &format!("message-timestamp-{id}"),
                0,
            )
            .map(|node| {
                let parts = children(&node);
                name(parts.first().unwrap_or(&node))
            })
            .unwrap_or_default();
            frame.messages.push(Message {
                id: id.into(),
                author: author.clone(),
                time,
                body: body.into(),
            });
        }
        Ok((!frame.channel.is_empty()).then_some(frame))
    }
}

fn message_id(value: &str) -> Option<(&str, &str)> {
    let (channel, id) = value.strip_prefix("chat-messages-")?.split_once('-')?;
    let numeric = |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit());
    (numeric(channel) && numeric(id)).then_some((channel, id))
}

fn elements(array: &IUIAutomationElementArray) -> Vec<IUIAutomationElement> {
    unsafe {
        (0..array.Length().unwrap_or(0))
            .filter_map(|i| array.GetElement(i).ok())
            .collect()
    }
}

fn children(element: &IUIAutomationElement) -> Vec<IUIAutomationElement> {
    unsafe { element.GetCachedChildren() }
        .map(|a| elements(&a))
        .unwrap_or_default()
}

fn has_id(node: &IUIAutomationElement, key: &str) -> bool {
    unsafe { node.CachedAutomationId() }.is_ok_and(|id| id == key)
}

fn by_id(node: &IUIAutomationElement, key: &str, depth: u8) -> Option<IUIAutomationElement> {
    if depth > 24 {
        return None;
    }
    if has_id(node, key) {
        return Some(node.clone());
    }
    children(node)
        .iter()
        .find_map(|child| by_id(child, key, depth + 1))
}

fn class(node: &IUIAutomationElement) -> String {
    unsafe { node.CachedClassName() }
        .unwrap_or_default()
        .to_string()
        .to_ascii_lowercase()
}

fn name(node: &IUIAutomationElement) -> String {
    unsafe { node.CachedName() }.unwrap_or_default().to_string()
}

fn append_body(node: &IUIAutomationElement, output: &mut String, depth: u8) {
    if depth > 48 {
        return;
    }
    let Ok(kind) = (unsafe { node.CachedControlType() }) else {
        return;
    };
    let class = class(node);
    if kind == UIA_EditControlTypeId
        || [
            "spoiler",
            "hiddenvisually",
            "edited_",
            "timestamp_",
            "blockquote",
            "forwardedmessage",
        ]
        .iter()
        .any(|part| class.contains(part))
    {
        return;
    }
    let children = children(node);
    if children.is_empty() {
        if kind == UIA_TextControlTypeId
            || kind == UIA_HyperlinkControlTypeId
            || class.contains("mention_")
            || class.contains("emoji_")
        {
            output.push_str(&name(node));
        }
    } else {
        for child in children {
            append_body(&child, output, depth + 1);
        }
    }
}

fn is_discord(pid: u32) -> bool {
    unsafe {
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return false;
        };
        let mut path = [0u16; 1024];
        let mut len = path.len() as u32;
        let found = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(path.as_mut_ptr()),
            &mut len,
        );
        let _ = CloseHandle(handle);
        found.is_ok()
            && String::from_utf16_lossy(&path[..len as usize])
                .rsplit('\\')
                .next()
                .is_some_and(|name| name.eq_ignore_ascii_case("Discord.exe"))
    }
}

// A numeric unread counter may wake the scan, but does not invalidate a list.
fn channel_title(title: &str) -> &str {
    title
        .strip_prefix('(')
        .and_then(|rest| rest.split_once(") "))
        .filter(|(n, _)| !n.is_empty() && n.bytes().all(|d| d.is_ascii_digit()))
        .map_or(title, |(_, title)| title)
}

struct WindowHint {
    hwnd: HWND,
    pid: u32,
    title: String,
    minimized: bool,
}

impl WindowHint {
    fn matches_current(&self) -> bool {
        unsafe {
            // HWNDs can be reused. Check the owning PID before reading any title.
            let mut pid = 0;
            GetWindowThreadProcessId(self.hwnd, Some(&mut pid));
            if pid != self.pid
                || !IsWindowVisible(self.hwnd).as_bool()
                || IsIconic(self.hwnd).as_bool() != self.minimized
            {
                return false;
            }
            if self.minimized {
                return true;
            }
            let mut buf = [0u16; 1024];
            let len = GetWindowTextW(self.hwnd, &mut buf) as usize;
            self.title.encode_utf16().eq(buf[..len].iter().copied())
        }
    }
}

fn locate() -> WinResult<Option<WindowHint>> {
    // EnumWindows invokes the callback synchronously. Restrict title reads to
    // verified Discord desktop processes and prefer the main window to popouts.
    unsafe extern "system" fn collect(hwnd: HWND, param: LPARAM) -> BOOL {
        unsafe {
            let mut class = [0u16; 80];
            let n = GetClassNameW(hwnd, &mut class);
            let mut pid = 0;
            if n > 0
                && IsWindowVisible(hwnd).as_bool()
                && GetWindow(hwnd, GW_OWNER).is_err()
                && String::from_utf16_lossy(&class[..n as usize]).starts_with("Chrome_WidgetWin_")
                && GetWindowThreadProcessId(hwnd, Some(&mut pid)) != 0
                && is_discord(pid)
            {
                let windows = &mut *(param.0 as *mut Vec<WindowHint>);
                let mut buf = [0u16; 1024];
                let n = GetWindowTextW(hwnd, &mut buf);
                windows.push(WindowHint {
                    hwnd,
                    pid,
                    title: String::from_utf16_lossy(&buf[..n as usize]),
                    minimized: IsIconic(hwnd).as_bool(),
                });
            }
        }
        BOOL(1)
    }
    let mut windows = Vec::<WindowHint>::new();
    unsafe {
        EnumWindows(
            Some(collect),
            LPARAM((&mut windows as *mut Vec<WindowHint>) as isize),
        )?;
        Ok(windows.into_iter().max_by_key(|hint| {
            let mut rect = RECT::default();
            let _ = GetWindowRect(hint.hwnd, &mut rect);
            let area =
                (rect.right as i64 - rect.left as i64) * (rect.bottom as i64 - rect.top as i64);
            (
                hint.title.ends_with(" - Discord") || hint.title == "Discord",
                !hint.minimized,
                area,
            )
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::{channel_title, message_id};

    #[test]
    fn unread_indicator_is_not_a_channel_change() {
        let title = "#test | Chat - Discord";
        assert_eq!(channel_title("(19) #test | Chat - Discord"), title);
        assert_eq!(channel_title("(a) room"), "(a) room");
        assert_eq!(channel_title(title), title);
    }

    #[test]
    fn extracts_only_complete_chat_row_ids() {
        assert_eq!(message_id("chat-messages-123-456"), Some(("123", "456")));
        for other in [
            "message-content-456",
            "chat-messages-a-456",
            "chat-messages--456",
            "chat-messages-123-",
            "chat-messages-123-456-extra",
            "other-chat-messages-123-456",
        ] {
            assert!(message_id(other).is_none());
        }
    }
}
