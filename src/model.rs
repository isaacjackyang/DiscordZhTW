use crate::{
    engine::{DeviceChoice, DeviceMode, Engine, GpuInfo},
    language::Language,
    reader::{Frame, Message, Reader},
    translate,
};
use std::{
    collections::VecDeque,
    fs,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicIsize, Ordering},
        mpsc, Arc,
    },
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

pub const DATA_READY: u32 = WM_APP + 7;
fn notify(window: &AtomicIsize) {
    let hwnd = window.load(Ordering::Acquire);
    if hwnd != 0 && hwnd != -1 {
        // Wake the UI thread only. All payloads stay in the Rust channels.
        unsafe {
            PostMessageW(hwnd as _, DATA_READY, 0, 0);
        }
    }
}

pub fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("LOCALAPPDATA").expect("LOCALAPPDATA")).join("DiscordZhTW")
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Translation,
    Both,
    Original,
}
impl Mode {
    pub fn from(i: i64) -> Self {
        match i {
            1 => Self::Both,
            2 => Self::Original,
            _ => Self::Translation,
        }
    }
}
pub struct Prefs {
    pub auto: bool,
    pub pin: bool,
    pub mode: Mode,
    pub font: i32,
    pub target: Language,
    pub draft_target: Language,
    pub draft_open: bool,
    pub ui_language: Language,
    pub device: DeviceChoice,
    single_gpu: Vec<String>,
    dual_gpus: Vec<String>,
    pub bounds: Option<[i32; 4]>,
}
impl Prefs {
    pub fn load() -> Self {
        Self::load_in(&home())
    }
    fn load_in(dir: &Path) -> Self {
        let v: serde_json::Value = fs::read(dir.join("preferences.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let dims = ["Left", "Top", "Width", "Height"]
            .map(|s| v[s].as_f64().unwrap_or_default().round() as i32);
        let ids = |key: &str| {
            let mut ids: Vec<String> = v[key]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|item| item.as_str())
                .filter(|id| id.starts_with("GPU-"))
                .map(str::to_owned)
                .collect();
            ids.sort_unstable();
            ids.dedup();
            ids
        };
        Self {
            auto: v["Auto"].as_bool().unwrap_or(true),
            pin: v["Pin"].as_bool().unwrap_or(false),
            mode: Mode::from(v["Display"].as_i64().unwrap_or_default()),
            target: Language::from_code(v["Target"].as_str().unwrap_or("zh-TW")),
            draft_target: Language::ALL
                .into_iter()
                .find(|lang| Some(lang.code()) == v["DraftTarget"].as_str())
                .unwrap_or(Language::English),
            draft_open: v["DraftOpen"].as_bool().unwrap_or(true),
            ui_language: Language::from_code(v["UiLanguage"].as_str().unwrap_or("zh-TW")),
            device: DeviceChoice::from_code(v["Device"].as_str().unwrap_or("auto")),
            single_gpu: ids("SingleGpu"),
            dual_gpus: ids("DualGpus"),
            font: v["Font"].as_i64().unwrap_or(15).clamp(13, 24) as i32,
            bounds: (dims[2] >= 350 && dims[3] >= 300).then_some(dims),
        }
    }
    pub fn gpu_ids(&self, choice: DeviceChoice) -> &[String] {
        match choice {
            DeviceChoice::SingleGpu => &self.single_gpu,
            DeviceChoice::DualGpu => &self.dual_gpus,
            _ => &[],
        }
    }
    pub fn save(&self) -> bool {
        self.save_in(&home())
    }
    fn save_in(&self, dir: &Path) -> bool {
        let [x, y, w, h] = self.bounds.unwrap_or_default();
        let data = serde_json::json!({
            "Auto":self.auto, "Pin":self.pin, "Font":self.font, "Display":self.mode as u8,
            "Target":self.target.code(), "UiLanguage":self.ui_language.code(),
            "DraftTarget":self.draft_target.code(), "DraftOpen":self.draft_open,
            "Device":self.device.code(),
            "SingleGpu":self.single_gpu, "DualGpus":self.dual_gpus,
            "Left":x, "Top":y, "Width":w, "Height":h
        });
        let tmp = dir.join("preferences.json.tmp");
        fs::write(&tmp, data.to_string())
            .and_then(|_| fs::rename(tmp, dir.join("preferences.json")))
            .is_ok()
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RowView {
    Original,
    Translation,
    AddedOriginal,
    AddedTranslation,
}
pub struct Row {
    pub msg: Message,
    pub result: Option<Result<String, String>>,
    pub view: Option<RowView>,
    pub wanted: bool,
    job: Option<Arc<AtomicBool>>,
}
impl Row {
    fn new(msg: Message) -> Self {
        Self {
            msg,
            result: None,
            view: None,
            wanted: false,
            job: None,
        }
    }
    pub fn translated(&self) -> Option<&str> {
        self.result.as_ref()?.as_ref().ok().map(String::as_str)
    }
    pub fn display(&self, global: Mode) -> Mode {
        match self.view {
            None => global,
            Some(RowView::Original) => Mode::Original,
            Some(RowView::Translation) => Mode::Translation,
            Some(RowView::AddedTranslation | RowView::AddedOriginal) => Mode::Both,
        }
    }
    pub fn translating(&self) -> bool {
        self.job.is_some() || self.wanted
    }
    pub fn action(&self, mode: Mode, ui: Language) -> &'static str {
        if self.translating() {
            return ui.pick(
                "翻譯中…",
                "翻訳中…",
                "Translating…",
                "Traduciendo…",
                "번역 중…",
            );
        }
        match self.result.as_ref() {
            None => ui.pick("翻譯", "翻訳", "Translate", "Traducir", "번역"),
            Some(Err(_)) => ui.pick("重試", "再試行", "Retry", "Reintentar", "다시 시도"),
            Some(Ok(t)) if t == &self.msg.body => "",
            Some(Ok(_)) => match self.display(mode) {
                Mode::Translation => ui.pick(
                    "顯示原文",
                    "原文を表示",
                    "Show original",
                    "Mostrar original",
                    "원문 보기",
                ),
                Mode::Original => ui.pick(
                    "顯示譯文",
                    "訳文を表示",
                    "Show translation",
                    "Mostrar traducción",
                    "번역문 보기",
                ),
                Mode::Both if self.view == Some(RowView::AddedTranslation) => ui.pick(
                    "收起譯文",
                    "訳文を隠す",
                    "Hide translation",
                    "Ocultar traducción",
                    "번역문 숨기기",
                ),
                Mode::Both => ui.pick(
                    "收起原文",
                    "原文を隠す",
                    "Hide original",
                    "Ocultar original",
                    "원문 숨기기",
                ),
            },
        }
    }
    fn start(
        &mut self,
        target: Language,
        engine: &Arc<Engine>,
        output: &mpsc::Sender<Answer>,
        window: &Arc<AtomicIsize>,
    ) {
        let cancel = Arc::new(AtomicBool::new(false));
        self.job = Some(cancel.clone());
        let (engine, tx, window) = (engine.clone(), output.clone(), window.clone());
        let input = self.msg.body.clone();
        thread::spawn(move || {
            let stopped = || cancel.load(Ordering::Acquire);
            let result = translate::run_to(&input, target, &stopped, |s, source| {
                engine.translate(s, source, target, &stopped)
            });
            if !stopped() && tx.send((cancel, result)).is_ok() {
                notify(&window);
            }
        });
    }
    fn owns(&self, token: &Arc<AtomicBool>) -> bool {
        self.job.as_ref().is_some_and(|t| Arc::ptr_eq(t, token))
    }
    fn finish(&mut self, answer: Result<String, String>) {
        self.result = Some(answer);
        self.job = None;
        self.wanted = false;
    }
    fn cancel(&mut self) {
        if let Some(flag) = self.job.take() {
            flag.store(true, Ordering::Release);
        }
    }
}
impl Drop for Row {
    fn drop(&mut self) {
        self.cancel();
    }
}
const CACHE_AGE: Duration = Duration::from_secs(300);
const CACHE_SIZE: usize = 192;
struct Cached {
    channel: String,
    body: String,
    translation: String,
    created: Instant,
}
pub struct Model {
    pub prefs: Prefs,
    pub rows: Vec<Row>,
    // Shares the translation scheduler, but never belongs to a channel or its cache.
    draft: Row,
    pub channel: String,
    pub room: String,
    pub discord: isize,
    pub sample: bool,
    pub read_error: bool,
    pub device_mode: DeviceMode,
    pub active_gpus: Vec<GpuInfo>,
    pub device_choice: DeviceChoice,
    warming: Option<thread::JoinHandle<()>>,
    recent: VecDeque<Cached>,
    window: Arc<AtomicIsize>,
    frames: mpsc::Receiver<Result<Frame, String>>,
    engine: Arc<Engine>,
    output: mpsc::Sender<Answer>,
    answers: mpsc::Receiver<Answer>,
}
type Answer = (Arc<AtomicBool>, Result<String, String>);
impl Model {
    pub fn new(sample: bool) -> Self {
        let (send, frames) = mpsc::sync_channel(1);
        let (output, answers) = mpsc::channel();
        let window = Arc::new(AtomicIsize::new(0));
        let mut prefs = Prefs::load();
        if !sample {
            // Prepare tokenization and the local character dictionaries off the UI thread.
            thread::spawn(|| {
                translate::local_only("软件 @test", Language::TraditionalChinese);
            });
            let receiver = window.clone();
            thread::spawn(move || {
                let mut reader = None;
                let mut last = None;
                let mut changed_at = Instant::now();
                loop {
                    if reader.is_none() {
                        reader = Reader::new().ok()
                    }
                    let result = reader
                        .as_mut()
                        .ok_or_else(|| "無法讀取 Discord".to_owned())
                        .and_then(Reader::read);
                    let visible = result.as_ref().is_ok_and(|f| !f.room.is_empty());
                    if result.is_err() {
                        reader = None;
                    }
                    if last.as_ref() != Some(&result) {
                        last = Some(result.clone());
                        changed_at = Instant::now();
                        if send.send(result).is_err() {
                            break;
                        }
                        notify(&receiver);
                    }
                    let ms = if !visible {
                        1600
                    } else if changed_at.elapsed() < Duration::from_secs(5) {
                        220
                    } else if changed_at.elapsed() < Duration::from_secs(25) {
                        450
                    } else {
                        850
                    };
                    // Watch only the verified Discord window title between full UIA scans.
                    let wait = Duration::from_millis(ms);
                    let start = Instant::now();
                    while start.elapsed() < wait {
                        let step = if reader.is_some() {
                            Duration::from_millis(40)
                        } else {
                            wait
                        };
                        thread::sleep(step.min(wait.saturating_sub(start.elapsed())));
                        if receiver.load(Ordering::Acquire) == -1 {
                            return;
                        }
                        if reader.as_ref().is_some_and(Reader::channel_hint_changed) {
                            break;
                        }
                    }
                }
            });
        } else {
            prefs.mode = Mode::Translation;
            prefs.auto = true;
            prefs.pin = false;
            prefs.font = 16;
            prefs.target = Language::TraditionalChinese;
            prefs.draft_target = Language::TraditionalChinese;
            prefs.draft_open = true;
            prefs.ui_language = Language::TraditionalChinese;
        }
        // A launch flag is temporary. Only an explicit menu selection persists.
        let device_choice = DeviceChoice::startup_override().unwrap_or(prefs.device);
        let engine = Arc::new(Engine::with_selection(
            device_choice,
            prefs.gpu_ids(device_choice),
        ));
        let (device_mode, active_gpus) = engine.device_snapshot().unwrap_or_default();
        let mut state = Self {
            prefs,
            rows: vec![],
            draft: Row::new(Message::default()),
            channel: String::new(),
            room: String::new(),
            discord: 0,
            sample,
            read_error: false,
            recent: VecDeque::new(),
            window,
            frames,
            device_mode,
            active_gpus,
            device_choice,
            warming: None,
            engine,
            output,
            answers,
        };
        if sample {
            state.room = "# game-night".into();
            state.channel = "test".into();
            for (idx, (name, text, src)) in [
                ("Mina", "嗨！你好嗎？", "¡Hola! ¿Cómo estás?"),
                (
                    "Haru",
                    "我們明天在咖啡廳玩嗎？",
                    "¿Jugamos mañana en el café?",
                ),
                ("Leo", "大家明天見！", "¡Adiós! Nos vemos mañana."),
                (
                    "Mina",
                    "那就晚上八點見吧！",
                    "¡Nos vemos a las ocho de la noche!",
                ),
            ]
            .into_iter()
            .enumerate()
            {
                let mut row = Row::new(Message {
                    id: idx.to_string(),
                    author: name.into(),
                    time: format!("20:3{idx}"),
                    body: src.into(),
                });
                row.result = Some(Ok(text.into()));
                state.rows.push(row)
            }
        }
        state
    }
    pub fn attach(&self, window: isize) {
        self.window.store(window, Ordering::Release);
    }
    pub fn refresh_device_mode(&mut self) -> bool {
        let Some((mode, gpus)) = self.engine.device_snapshot() else {
            return false;
        };
        let finished = self
            .warming
            .as_ref()
            .is_some_and(thread::JoinHandle::is_finished);
        if finished {
            self.warming = None;
        }
        let changed = finished || self.device_mode != mode || self.active_gpus != gpus;
        self.device_mode = mode;
        self.active_gpus = gpus;
        changed
    }
    fn warm_up(&mut self) {
        if self.sample || self.warming.is_some() {
            return;
        }
        let engine = self.engine.clone();
        self.warming = Some(thread::spawn(move || engine.warm_up()));
    }
    fn replace_engine(&mut self) {
        self.draft.cancel();
        self.engine.stop();
        self.warming = None;
        self.engine = Arc::new(Engine::with_selection(
            self.device_choice,
            self.prefs.gpu_ids(self.device_choice),
        ));
        self.refresh_device_mode();
    }
    pub fn set_device(&mut self, choice: DeviceChoice, mut ids: Vec<String>) {
        ids.sort_unstable();
        let same_cards = self.prefs.gpu_ids(choice) == ids;
        match choice {
            DeviceChoice::SingleGpu => self.prefs.single_gpu = ids,
            DeviceChoice::DualGpu => self.prefs.dual_gpus = ids,
            _ => {}
        }
        self.prefs.device = choice;
        if same_cards
            && self.device_choice == choice
            && (self.warming.is_some()
                || matches!(
                    (choice, self.device_mode),
                    (DeviceChoice::Cpu, DeviceMode::Cpu)
                        | (DeviceChoice::SingleGpu, DeviceMode::Gpu)
                        | (DeviceChoice::DualGpu, DeviceMode::DualGpu)
                        | (
                            DeviceChoice::Auto,
                            DeviceMode::Cpu | DeviceMode::Gpu | DeviceMode::DualGpu
                        )
                ))
        {
            return;
        }
        self.device_choice = choice;
        for row in &mut self.rows {
            row.cancel();
            if self.prefs.auto && matches!(row.result, Some(Err(_))) {
                row.result = None;
            }
        }
        // Device changes never invalidate completed text, row views or cache.
        self.replace_engine();
        if self.prefs.auto && !self.room.is_empty() {
            self.warm_up();
        }
        self.pump();
    }
    fn merge(&mut self, frame: Frame) -> bool {
        let same_window = self.discord == frame.window;
        self.discord = frame.window;
        if same_window
            && self.room == frame.room
            && self.channel == frame.channel
            && frame.messages.iter().eq(self.rows.iter().map(|r| &r.msg))
        {
            return false;
        }
        if !same_window || self.channel != frame.channel {
            self.rows.clear();
        }
        if !same_window || frame.room.is_empty() {
            self.recent.clear();
        }
        self.channel = frame.channel;
        self.room = frame.room;
        let mut old = std::mem::take(&mut self.rows);
        for msg in frame.messages {
            if let Some(idx) = old
                .iter()
                .position(|r| r.msg.id == msg.id && r.msg.body == msg.body)
            {
                let mut row = old.swap_remove(idx);
                row.msg = msg;
                self.rows.push(row);
            } else {
                let mut row = Row::new(msg);
                if self.prefs.auto {
                    if let Some(cached) = self.recent.iter().rev().find(|c| {
                        c.channel == self.channel
                            && c.body == row.msg.body
                            && c.created.elapsed() < CACHE_AGE
                    }) {
                        row.result = Some(Ok(cached.translation.clone()));
                    }
                }
                self.rows.push(row)
            }
        }
        true
    }
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        while self
            .recent
            .front()
            .is_some_and(|e| e.created.elapsed() >= CACHE_AGE)
        {
            self.recent.pop_front();
        }
        while let Ok(result) = self.frames.try_recv() {
            changed |= self.read_error != result.is_err();
            self.read_error = result.is_err();
            changed |= self.merge(result.unwrap_or_default());
        }
        let mut draft_done = false;
        while let Ok((token, answer)) = self.answers.try_recv() {
            if self.draft.owns(&token) {
                self.draft.finish(answer);
                draft_done = true;
                continue;
            }
            if let Some(row) = self.rows.iter_mut().find(|r| r.owns(&token)) {
                if self.prefs.auto {
                    if let Ok(ref t) = answer {
                        if self.recent.len() == CACHE_SIZE {
                            self.recent.pop_front();
                        }
                        self.recent.push_back(Cached {
                            channel: self.channel.clone(),
                            body: row.msg.body.clone(),
                            translation: t.clone(),
                            created: Instant::now(),
                        });
                    }
                }
                row.finish(answer);
                changed = true;
                // A repeated line in the same channel needs only one inference.
                if let Some(entry) = self
                    .recent
                    .back()
                    .filter(|_| self.prefs.auto && row.translated().is_some())
                {
                    for other in &mut self.rows {
                        if other.result.is_none()
                            && other.msg.body == entry.body
                            && other.job.is_none()
                        {
                            other.result = Some(Ok(entry.translation.clone()));
                            other.wanted = false;
                        }
                    }
                }
            }
        }
        if changed || draft_done {
            self.pump();
        }
        changed
    }
    pub fn pump(&mut self) {
        if self.sample {
            return;
        }
        let mut running: Vec<_> = self
            .rows
            .iter()
            .filter(|r| r.job.is_some())
            .map(|r| r.msg.body.clone())
            .collect();
        let mut free = self.engine.capacity().saturating_sub(running.len());
        // A reply gets the next available slot, even when the chat feed is paused.
        if free > 0 && self.draft.wanted && self.draft.job.is_none() {
            self.draft.start(
                self.prefs.draft_target,
                &self.engine,
                &self.output,
                &self.window,
            );
        }
        if self.draft.job.is_some() {
            free = free.saturating_sub(1);
        }
        for priority in [true, false] {
            for row in self.rows.iter_mut().rev() {
                if row.result.is_some()
                    || row.job.is_some()
                    || row.wanted != priority
                    || (!self.prefs.auto && !row.wanted)
                    || (self.prefs.auto && running.contains(&row.msg.body))
                {
                    continue;
                }
                if let Some(local) = translate::local_only(&row.msg.body, self.prefs.target) {
                    row.result = Some(Ok(local));
                    row.wanted = false;
                    continue;
                }
                if free == 0 {
                    continue;
                }
                row.start(self.prefs.target, &self.engine, &self.output, &self.window);
                running.push(row.msg.body.clone());
                free -= 1;
            }
        }
        if self.device_choice == DeviceChoice::DualGpu
            && self.device_mode == DeviceMode::Standby
            && (!running.is_empty() || self.draft.job.is_some())
        {
            self.warm_up();
        }
    }
    pub fn draft_result(&self) -> Option<&Result<String, String>> {
        self.draft.result.as_ref()
    }
    pub fn set_draft_target(&mut self, target: Language) {
        if self.prefs.draft_target != target {
            self.prefs.draft_target = target;
            self.prepare_draft();
            self.pump();
        }
    }
    pub fn set_draft(&mut self, text: String) {
        if self.draft.msg.body == text {
            return;
        }
        self.draft.msg.body = text;
        self.prepare_draft();
        self.pump();
    }
    pub fn retry_draft(&mut self) {
        if matches!(self.draft.result, Some(Err(_))) {
            self.prepare_draft();
            self.pump();
        }
    }
    fn prepare_draft(&mut self) {
        self.draft.cancel();
        self.draft.result = None;
        self.draft.wanted = !self.draft.msg.body.trim().is_empty();
        if self.draft.wanted {
            if let Some(local) =
                translate::local_only(&self.draft.msg.body, self.prefs.draft_target)
            {
                self.draft.finish(Ok(local));
            }
        }
    }
    pub fn set_target(&mut self, target: Language) {
        if self.prefs.target == target {
            return;
        }
        self.prefs.target = target;
        self.recent.clear();
        for row in &mut self.rows {
            row.cancel();
            row.view = None;
            row.wanted = false;
            row.result = None;
        }
        self.pump();
    }
    pub fn toggle(&mut self) {
        self.prefs.auto = !self.prefs.auto;
        self.recent.clear();
        for row in &mut self.rows {
            row.cancel();
            row.view = None;
            row.wanted = false;
            if !self.prefs.auto || matches!(row.result, Some(Err(_))) {
                row.result = None;
            }
        }
        if !self.prefs.auto {
            self.replace_engine();
        }
        self.pump();
    }
    pub fn flip(&mut self, id: &str) {
        let Some(row) = self.rows.iter_mut().find(|r| r.msg.id == id) else {
            return;
        };
        if row.job.is_some() {
            return;
        }
        if row.translated().is_none() {
            row.result = None;
            row.wanted = true;
            row.view = Some(RowView::AddedTranslation);
            self.pump();
            return;
        }
        let mode = self.prefs.mode;
        // Collapse only the language added to this message.
        row.view = match row.display(mode) {
            Mode::Both if row.view == Some(RowView::AddedTranslation) => Some(RowView::Original),
            Mode::Both => Some(RowView::Translation),
            Mode::Original => Some(RowView::AddedTranslation),
            Mode::Translation if mode == Mode::Both => None,
            Mode::Translation => Some(RowView::AddedOriginal),
        }
    }
    pub fn status(&self) -> String {
        let ui = self.prefs.ui_language;
        if self.read_error {
            return ui
                .pick(
                    "正在重新連接 Discord",
                    "Discord に再接続中",
                    "Reconnecting to Discord",
                    "Reconectando a Discord",
                    "Discord에 다시 연결 중",
                )
                .into();
        }
        if self.discord == 0 && !self.sample {
            return ui
                .pick(
                    "等待 Discord 視窗",
                    "Discord を待機中",
                    "Waiting for Discord",
                    "Esperando a Discord",
                    "Discord 대기 중",
                )
                .into();
        }
        if self.rows.is_empty() {
            return ui
                .pick(
                    "請開啟有文字訊息的聊天室",
                    "チャットを開いてください",
                    "Open a chat with messages",
                    "Abre un chat con mensajes",
                    "메시지가 있는 채팅을 여세요",
                )
                .into();
        }
        if self.warming.is_some() {
            return match self.device_choice {
                DeviceChoice::Cpu => ui.pick(
                    "正在載入 CPU 引擎",
                    "CPU エンジンを準備中",
                    "Loading CPU engine",
                    "Cargando motor de CPU",
                    "CPU 엔진 로드 중",
                ),
                DeviceChoice::SingleGpu => ui.pick(
                    "正在載入單 GPU 引擎",
                    "GPU 1 枚で準備中",
                    "Loading on 1 GPU",
                    "Cargando en 1 GPU",
                    "GPU 1개로 로드 중",
                ),
                DeviceChoice::DualGpu => ui.pick(
                    "正在載入雙 GPU 引擎",
                    "GPU 2 枚で準備中",
                    "Loading on 2 GPUs",
                    "Cargando en 2 GPU",
                    "GPU 2개로 로드 중",
                ),
                DeviceChoice::Auto => ui.pick(
                    "正在自動選擇裝置",
                    "デバイスを自動選択中",
                    "Selecting device",
                    "Eligiendo dispositivo",
                    "장치 자동 선택 중",
                ),
            }
            .into();
        }
        let n = self
            .rows
            .iter()
            .filter(|r| r.result.is_none() && (self.prefs.auto || r.wanted))
            .count();
        if n != 0 {
            return match ui {
                Language::TraditionalChinese => format!("本機翻譯中 · 剩餘 {n} 則"),
                Language::Japanese => format!("翻訳中 · 残り {n} 件"),
                Language::English => format!("Translating · {n} left"),
                Language::Spanish if n == 1 => "Traduciendo · Queda 1".into(),
                Language::Spanish => format!("Traduciendo · Quedan {n}"),
                Language::Korean => format!("번역 중 · {n}개 남음"),
            };
        }
        if let Some(error) = self
            .rows
            .iter()
            .find_map(|r| r.result.as_ref()?.as_ref().err())
        {
            let retry = ui.pick("可重試", "再試行", "Retry", "Reintentar", "다시 시도");
            return format!("{retry} · {}", ui.error_text(error));
        }
        if self.prefs.auto {
            match (self.device_choice, self.device_mode) {
                (DeviceChoice::DualGpu, DeviceMode::Gpu) => {
                    return ui
                        .pick(
                            "雙卡未就緒，使用單卡",
                            "GPU 1 枚のみ使用中",
                            "Only 1 GPU available",
                            "Solo hay 1 GPU disponible",
                            "GPU 1개만 사용 가능",
                        )
                        .into()
                }
                (DeviceChoice::SingleGpu | DeviceChoice::DualGpu, DeviceMode::Cpu) => {
                    return ui
                        .pick(
                            "GPU 未就緒，使用 CPU",
                            "GPU が使えないため CPU を使用中",
                            "GPU unavailable · Using CPU",
                            "GPU no disponible · Usando CPU",
                            "GPU를 사용할 수 없어 CPU 사용 중",
                        )
                        .into()
                }
                _ => {}
            }
            ui.pick(
                "本機離線翻譯",
                "オフライン翻訳",
                "Offline translation",
                "Traducción local",
                "오프라인 번역",
            )
        } else {
            ui.pick(
                "已關閉自動翻譯",
                "自動翻訳オフ",
                "Auto-translate off",
                "Traducción automática desactivada",
                "자동 번역 꺼짐",
            )
        }
        .into()
    }
    pub fn shutdown(&mut self) {
        self.window.store(-1, Ordering::Release);
        self.draft.cancel();
        self.rows.clear();
        self.engine.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn frame(channel: &str, ids: &[&str]) -> Frame {
        Frame {
            channel: channel.to_owned(),
            room: channel.to_owned(),
            messages: ids
                .iter()
                .map(|id| Message {
                    id: (*id).into(),
                    body: "¡Hola!".into(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }
    }
    #[test]
    fn legacy_settings_and_device_persistence() {
        let dir = std::env::temp_dir().join(format!("DiscordZhTW-prefs-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let settings = dir.join("preferences.json");
        fs::write(&settings, r#"{"Auto":false,"Display":1,"Target":"ko"}"#).unwrap();
        let mut prefs = Prefs::load_in(&dir);
        assert_eq!(prefs.device, DeviceChoice::Auto);
        assert_eq!(prefs.ui_language, Language::TraditionalChinese);
        assert_eq!(prefs.draft_target, Language::English);
        assert!(prefs.draft_open);
        assert!(prefs.gpu_ids(DeviceChoice::SingleGpu).is_empty());
        prefs.draft_target = Language::Japanese;
        prefs.draft_open = false;
        prefs.single_gpu = vec!["GPU-2".into()];
        prefs.dual_gpus = vec!["GPU-0".into(), "GPU-3".into()];
        prefs.ui_language = Language::Spanish;
        for choice in [
            DeviceChoice::Cpu,
            DeviceChoice::SingleGpu,
            DeviceChoice::DualGpu,
            DeviceChoice::Auto,
        ] {
            prefs.device = choice;
            assert!(prefs.save_in(&dir));
            prefs = Prefs::load_in(&dir);
            assert_eq!(prefs.device, choice);
            assert_eq!(prefs.gpu_ids(DeviceChoice::SingleGpu), ["GPU-2"]);
            assert_eq!(prefs.gpu_ids(DeviceChoice::DualGpu), ["GPU-0", "GPU-3"]);
            assert!(prefs.gpu_ids(DeviceChoice::Auto).is_empty());
            assert!(!prefs.auto);
            assert_eq!(prefs.mode, Mode::Both);
            assert_eq!(prefs.target, Language::Korean);
            assert_eq!(prefs.draft_target, Language::Japanese);
            assert!(!prefs.draft_open);
            assert_eq!(prefs.ui_language, Language::Spanish);
        }
        prefs.target = Language::English;
        for ui in Language::ALL {
            prefs.ui_language = ui;
            prefs.draft_target = ui;
            assert!(prefs.save_in(&dir));
            prefs = Prefs::load_in(&dir);
            assert_eq!(prefs.ui_language, ui);
            assert_eq!(prefs.target, Language::English);
            assert_eq!(prefs.draft_target, ui);
        }
        fs::write(
            &settings,
            r#"{"UiLanguage":"unknown","Target":"es","DraftTarget":"?"}"#,
        )
        .unwrap();
        let recovered = Prefs::load_in(&dir);
        assert_eq!(recovered.ui_language, Language::TraditionalChinese);
        assert_eq!(recovered.target, Language::Spanish);
        assert_eq!(recovered.draft_target, Language::English);
        fs::remove_file(settings).unwrap();
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn draft_is_independent_of_chat_target_even_without_discord() {
        use Language::*;
        let mut app = Model::new(true);
        app.merge(Frame::default());
        app.toggle();
        app.set_draft("立入禁止\r\n@Kai".into());
        assert_eq!(
            app.draft_result().unwrap().as_deref(),
            Ok("禁止進入\r\n@Kai")
        );
        app.set_draft_target(Japanese);
        assert_eq!(
            app.draft_result().unwrap().as_deref(),
            Ok("立入禁止\r\n@Kai")
        );
        assert_eq!(app.prefs.target, TraditionalChinese);
        app.set_draft_target(TraditionalChinese);
        app.set_target(Korean);
        assert_eq!(
            app.draft_result().unwrap().as_deref(),
            Ok("禁止進入\r\n@Kai")
        );
        app.set_draft_target(Korean);
        assert!(app.draft_result().is_none() && app.draft.wanted);
        app.set_draft(" \r\n".into());
        assert!(app.draft_result().is_none() && !app.draft.wanted);
    }

    #[test]
    fn draft_answers_are_private_and_cannot_replace_newer_input() {
        let mut app = Model::new(true);
        app.set_draft_target(Language::English);
        let token = || Arc::new(AtomicBool::new(false));
        let first = token();
        app.set_draft("我今天有空".into());
        app.draft.job = Some(first.clone());
        app.set_draft("我明天有空".into());
        let second = token();
        app.draft.job = Some(second.clone());
        app.set_draft_target(Language::Spanish);
        let third = token();
        app.draft.job = Some(third.clone());
        app.merge(frame("b", &["3"]));
        app.set_target(Language::Korean);
        assert!(!third.load(Ordering::Acquire));
        for old in [first, second] {
            assert!(old.load(Ordering::Acquire));
            app.output.send((old, Ok("stale".into()))).unwrap();
        }
        assert!(!app.poll());
        assert!(app.draft_result().is_none());
        app.output
            .send((third, Ok("Mañana estoy libre".into())))
            .unwrap();
        assert!(!app.poll());
        assert_eq!(
            app.draft_result().unwrap().as_deref(),
            Ok("Mañana estoy libre")
        );
        assert!(app.recent.is_empty() && app.rows[0].result.is_none());
        app.set_draft("等一下".into());
        let cleared = token();
        app.draft.job = Some(cleared.clone());
        app.set_draft(String::new());
        assert!(cleared.load(Ordering::Acquire));
        app.output.send((cleared, Ok("stale".into()))).unwrap();
        assert!(!app.poll());
        assert!(app.draft_result().is_none() && !app.draft.wanted);
    }

    #[test]
    fn draft_retains_pending_work_across_engine_restarts_and_can_retry() {
        let mut app = Model::new(true);
        app.set_device(DeviceChoice::Cpu, vec![]);
        app.set_draft_target(Language::English);
        app.set_draft("我明天有空".into());
        let first = Arc::new(AtomicBool::new(false));
        app.draft.job = Some(first.clone());
        app.toggle();
        assert!(first.load(Ordering::Acquire) && app.draft.wanted);
        let second = Arc::new(AtomicBool::new(false));
        app.draft.job = Some(second.clone());
        app.set_device(DeviceChoice::SingleGpu, vec![]);
        assert!(second.load(Ordering::Acquire) && app.draft.wanted);
        let third = Arc::new(AtomicBool::new(false));
        app.draft.job = Some(third.clone());
        app.output.send((third, Err("test error".into()))).unwrap();
        assert!(!app.poll());
        assert!(app.draft_result().unwrap().is_err() && !app.draft.wanted);
        app.retry_draft();
        assert!(app.draft_result().is_none() && app.draft.wanted);
    }

    #[test]
    fn draft_waits_for_a_free_slot_and_gets_priority_over_chat() {
        let mut app = Model::new(true);
        app.set_device(DeviceChoice::Cpu, vec![]);
        // A stopped engine permits checking scheduling without launching a model.
        app.engine.stop();
        let slots = app.engine.capacity();
        app.merge(frame("busy", &vec!["id"; slots + 1]));
        for (i, row) in app.rows.iter_mut().enumerate() {
            row.msg.body = format!("Can we meet tomorrow near station {i}?");
            if i < slots {
                row.job = Some(Arc::new(AtomicBool::new(false)));
            }
        }
        app.sample = false;
        app.set_draft("Can we meet today instead?".into());
        assert!(app.draft.wanted && app.draft.job.is_none());
        let first = app.rows[0].job.clone().unwrap();
        app.output.send((first, Ok("test".into()))).unwrap();
        assert!(app.poll());
        assert!(app.draft.job.is_some());
        assert!(app.rows[slots].job.is_none());
        app.shutdown();
    }

    #[test]
    fn changing_interface_relabels_live_status_without_restarting_translation() {
        let mut app = Model::new(true);
        let token = Arc::new(AtomicBool::new(false));
        app.rows[0].result = None;
        app.rows[0].job = Some(token.clone());
        app.prefs.ui_language = Language::English;
        assert_eq!(app.status(), "Translating · 1 left");
        app.prefs.ui_language = Language::Japanese;
        assert_eq!(app.status(), "翻訳中 · 残り 1 件");
        assert_eq!(app.prefs.target, Language::TraditionalChinese);
        assert!(!token.load(Ordering::Acquire));
        app.output.send((token, Err("OS error 5".into()))).unwrap();
        app.poll();
        assert_eq!(app.status(), "再試行 · OS error 5");
        app.prefs.ui_language = Language::Spanish;
        assert_eq!(app.status(), "Reintentar · OS error 5");
    }

    #[test]
    fn changing_devices_keeps_visible_text_and_rejects_stale_answers() {
        let mut app = Model::new(true);
        app.set_device(DeviceChoice::Cpu, vec![]);
        app.flip("0");
        let original = app.rows[0].translated().unwrap().to_owned();
        let token = Arc::new(AtomicBool::new(false));
        app.rows[1].result = None;
        app.rows[1].job = Some(token.clone());
        app.rows[1].wanted = true;
        app.set_device(DeviceChoice::DualGpu, vec![]);
        assert!(token.load(Ordering::Acquire));
        app.output.send((token, Ok("舊引擎".into()))).unwrap();
        app.poll();
        assert!(app.rows[1].result.is_none() && app.rows[1].wanted);
        assert_eq!(app.rows[0].translated(), Some(original.as_str()));
        assert_eq!(app.rows[0].display(app.prefs.mode), Mode::Both);
        assert_eq!(app.prefs.device, DeviceChoice::DualGpu);
        app.toggle();
        app.set_device(DeviceChoice::SingleGpu, vec![]);
        assert!(!app.prefs.auto);
        assert_eq!(app.device_mode, DeviceMode::Standby);
        assert!(app.warming.is_none());
        app.toggle();
        assert_eq!(app.device_choice, DeviceChoice::SingleGpu);
    }

    #[test]
    fn cache_only_matches_same_text_channel_and_language() {
        let mut app = Model::new(true);
        app.merge(frame("a", &["1", "2"]));
        let token = Arc::new(AtomicBool::new(false));
        app.rows[0].job = Some(token.clone());
        app.output.send((token, Ok("你好！".to_owned()))).unwrap();
        app.poll();
        assert_eq!(app.rows[1].translated(), Some("你好！"));
        app.prefs.ui_language = Language::Japanese;
        app.merge(frame("a", &["3"]));
        assert_eq!(app.rows[0].translated(), Some("你好！"));
        let mut edited = frame("a", &["3"]);
        edited.messages[0].body = "¡Adiós!".into();
        app.merge(edited);
        assert!(app.rows[0].result.is_none());
        app.merge(frame("b", &["4"]));
        assert!(app.rows[0].result.is_none());
        app.merge(frame("a", &["1"]));
        assert_eq!(app.rows[0].translated(), Some("你好！"));
        app.set_target(Language::Spanish);
        app.merge(frame("a", &["5"]));
        assert!(app.rows[0].result.is_none());
    }

    #[test]
    fn old_answers_cannot_fill_a_new_channel_or_language() {
        let mut app = Model::new(true);
        app.merge(frame("a", &["1"]));
        let first = Arc::new(AtomicBool::new(false));
        app.rows[0].job = Some(first.clone());
        app.merge(frame("b", &["1"]));
        assert!(first.load(Ordering::Acquire));
        let second = Arc::new(AtomicBool::new(false));
        app.rows[0].job = Some(second.clone());
        app.set_target(Language::Korean);
        assert!(second.load(Ordering::Acquire));
        for token in [first, second] {
            app.output.send((token, Ok("你好！".into()))).unwrap();
        }
        app.poll();
        assert!(app.rows[0].result.is_none());
        assert!(app.recent.is_empty());
    }

    #[test]
    fn recent_entries_expire_and_clear_when_hidden_or_disabled() {
        let mut app = Model::new(true);
        app.merge(frame("a", &["1"]));
        let seed = || Cached {
            channel: "a".into(),
            body: "¡Hola!".into(),
            translation: "你好！".into(),
            created: Instant::now(),
        };
        app.recent.push_back(Cached {
            created: Instant::now() - CACHE_AGE,
            ..seed()
        });
        app.merge(frame("a", &["2"]));
        assert!(app.rows[0].result.is_none());
        app.poll();
        assert!(app.recent.is_empty());
        app.recent.push_back(seed());
        app.merge(Frame::default());
        assert!(app.recent.is_empty());
        app.recent.push_back(seed());
        app.toggle();
        assert!(app.recent.is_empty());
    }
}
#[cfg(test)]
mod burst {
    use super::*;
    #[test]
    #[ignore = "uses two available GPUs and the installed model"]
    fn select_physical_gpus() {
        let cards: Vec<_> = crate::engine::list_gpus()
            .into_iter()
            .filter(|gpu| gpu.free_mib >= 5500 && gpu.usage < 40)
            .take(2)
            .collect();
        assert_eq!(cards.len(), 2, "requires two available cards");
        let [a, b] = [cards[0].uuid.clone(), cards[1].uuid.clone()];
        let mut app = Model::new(true);
        app.sample = false;
        for (mode, ids, expected) in [
            (DeviceChoice::SingleGpu, vec![a.clone()], vec![a.clone()]),
            (DeviceChoice::SingleGpu, vec![b.clone()], vec![b.clone()]),
            (
                DeviceChoice::DualGpu,
                vec![b.clone(), a.clone()],
                vec![a, b.clone()],
            ),
            (
                DeviceChoice::DualGpu,
                vec![b.clone(), "GPU-missing".into()],
                vec![b],
            ),
            (DeviceChoice::SingleGpu, vec!["GPU-missing".into()], vec![]),
        ] {
            app.set_device(mode, ids);
            let start = Instant::now();
            app.rows[1].result = None;
            app.pump();
            loop {
                app.poll();
                app.refresh_device_mode();
                if app.warming.is_none() && app.rows[1].result.is_some() {
                    break;
                }
                assert!(start.elapsed().as_secs() < 45);
                thread::sleep(Duration::from_millis(20));
            }
            assert!(app.rows[1].translated().is_some_and(|s| s.contains("明天")));
            let current: Vec<_> = app.active_gpus.iter().map(|gpu| gpu.uuid.clone()).collect();
            let labels: Vec<_> = app.active_gpus.iter().map(|g| (g.index, &g.name)).collect();
            eprintln!("{mode:?} -> {:?} {labels:?}", app.device_mode);
            assert!(current == expected);
            if expected.is_empty() {
                assert_eq!(app.device_mode, DeviceMode::Cpu);
            }
        }
        app.shutdown();
    }

    #[test]
    #[ignore = "loads the installed model for each menu choice"]
    fn switch_devices_live() {
        let mut app = Model::new(true);
        app.sample = false;
        let previous = app.rows[0].translated().unwrap().to_owned();
        app.flip("0");
        for choice in [
            DeviceChoice::Cpu,
            DeviceChoice::SingleGpu,
            DeviceChoice::DualGpu,
            DeviceChoice::Auto,
        ] {
            app.set_device(choice, vec![]);
            let start = Instant::now();
            app.rows[1].result = None;
            app.pump();
            loop {
                app.poll();
                app.refresh_device_mode();
                if app.warming.is_none() && app.rows[1].result.is_some() {
                    break;
                }
                assert!(start.elapsed().as_secs() < 45);
                thread::sleep(Duration::from_millis(25));
            }
            assert!(app.rows[1].translated().is_some_and(|s| s.contains("明天")));
            assert_eq!(app.rows[0].translated(), Some(previous.as_str()));
            assert_eq!(app.rows[0].display(app.prefs.mode), Mode::Both);
            assert_ne!(app.device_mode, DeviceMode::Standby);
            if choice == DeviceChoice::Cpu {
                assert_eq!(app.device_mode, DeviceMode::Cpu);
            }
            if choice == DeviceChoice::SingleGpu {
                assert!(matches!(app.device_mode, DeviceMode::Cpu | DeviceMode::Gpu));
            }
            eprintln!("{choice:?} -> {:?}, {:?}", app.device_mode, start.elapsed());
        }
        app.shutdown();
    }

    #[test]
    #[ignore = "uses the installed model while switching channels during work"]
    fn rapid_channel_changes() {
        let mut app = Model::new(true);
        app.sample = false;
        for round in 0..8 {
            let messages = (0..24)
                .map(|n| Message {
                    id: n.to_string(),
                    body: format!(
                        "Can we meet tomorrow near the station at platform {}?",
                        10 + n + 100 * round
                    ),
                    ..Default::default()
                })
                .collect();
            app.merge(Frame {
                window: 1,
                room: "sample".into(),
                channel: round.to_string(),
                messages,
            });
            app.pump();
            if round == 3 || round == 7 {
                let start = Instant::now();
                while app.rows.iter().any(|r| r.result.is_none()) {
                    assert!(start.elapsed().as_secs() < 60);
                    thread::sleep(Duration::from_millis(2));
                    app.poll();
                }
                let mut mismatches = 0;
                for (n, row) in app.rows.iter().enumerate() {
                    let marker = (10 + n + 100 * round).to_string();
                    if !row.translated().is_some_and(|t| t.contains(&marker)) {
                        mismatches += 1;
                        eprintln!("missing {marker} in {:?}", row.result);
                    }
                }
                assert_eq!(mismatches, 0);
                eprintln!("24 rows after rapid changes: {:?}", start.elapsed());
            } else {
                thread::sleep(Duration::from_millis(75));
            }
        }
        app.shutdown();
    }

    #[test]
    #[ignore = "uses the installed model and synthetic channels"]
    fn channel_burst() {
        let sets = [[
            "Does anyone know if we can start our game before the maintenance starts tonight?",
            "¿Alguien tiene tiempo para revisar mi mapa nuevo antes de la próxima reunión?",
            "明日の午後は仕事があるので、夜から一緒に遊びませんか？",
            "새로운 게임을 시작하려면 먼저 어떤 캐릭터를 선택해야 하나요?",
            "I just updated the game. Can you please check if the new settings work for you?",
            "Hoy hace un tiempo estupendo para salir a dar un paseo por el parque con la familia.",
            "新しいバージョンをダウンロードしてから、もう一度試してください。",
            "혹시 내일 저녁에 같이 게임을 하고 싶은 분이 계신가요?",
            "Thanks for the feedback, we will make the buttons easier to find in the next update!",
            "¡Qué alegría verte de nuevo! ¿Cómo has estado durante estas últimas semanas?",
            "週末にみんなで集まって新しいゲームを試してみたいです。",
            "Please let me know when you are ready and I will send you the invitation.",
        ],[
            "Which areas of the map should we explore before the storm starts?",
            "La actualización de hoy mejora el rendimiento y soluciona varios errores del mapa.",
            "明日の試合は何時から始まりますか？時間があれば応援に行きます。",
            "오늘 저녁에는 친구들이랑 새로운 지도를 탐험해 보고 싶어요.",
            "There are still three spaces available for anyone who would like to join the next match.",
            "¿Hay alguien que pueda ayudarme a terminar la última parte de esta misión?",
            "週末に東京から大阪まで新幹線で行く予定です。おすすめのお店はありますか？",
            "다음 주부터는 정해진 시간에 모여서 함께 연습하면 좋겠어요.",
            "Remember to save a backup of the configuration before trying the new version.",
            "El equipo azul necesita dos jugadores más para empezar la partida esta noche.",
            "新しい設定を有効にすると、映像がもっと滑らかになります。",
            "I can take notes during the meeting and share a summary with everyone later.",
        ],[
            "Would you like me to bring anything to the party this weekend?",
            "¿Sabes si hay una forma de cambiar los controles desde el menú principal?",
            "今日は暑いので、駅の近くで冷たい飲み物を買いましょう。",
            "지금 회의가 끝났어요. 기다려 주셔서 정말 감사합니다.",
            "When you arrive at the station, turn right and head toward the museum.",
            "Voy a probar esta nueva estrategia con mis amigos después de la cena.",
            "新しいパソコンを買ったので、今度は一緒にゲームができます。",
            "이 사진을 찍은 곳이 어디인지 알려 줄 수 있을까요?",
            "Thanks for sharing these examples. The last one works perfectly on my computer.",
            "La próxima vez deberíamos reservar una mesa antes de salir de casa.",
            "私は少し遅れて参加しますので、先に始めてください。",
            "We have just enough time to finish this level before the server closes.",
        ],[
            "I have been looking for a good place to learn how to draw characters.",
            "¿Qué te parece si mañana nos encontramos en la cafetería de la esquina?",
            "電車の中で忘れ物をしたので、駅員さんに聞いてみます。",
            "게임이 끝나면 같이 저녁을 먹으러 가는 게 어때요?",
            "My headphones stopped working during the call but I can still hear the music.",
            "Esta mañana encontré una tienda pequeña que vende libros de segunda mano.",
            "この問題について詳しく説明してくれてありがとうございます。",
            "친구에게 선물할 책을 찾고 있는데 추천해 주실 수 있나요?",
            "Can you make the text a little larger so I can read the instructions?",
            "Me gustaría aprender a cocinar algo diferente este fin de semana.",
            "もう少し時間があれば、庭の花の写真を撮りたいです。",
            "Let's check the final score before deciding which team should play next.",
        ]];
        let mut app = Model::new(true);
        app.sample = false;
        for round in 0..5 {
            let inputs = &sets[if round == 4 { 2 } else { round }];
            let frame = Frame {
                window: 1,
                room: "sample".into(),
                channel: if round == 4 {
                    "2".into()
                } else {
                    round.to_string()
                },
                messages: inputs
                    .iter()
                    .enumerate()
                    .map(|(n, s)| Message {
                        id: n.to_string(),
                        body: s.to_string(),
                        ..Default::default()
                    })
                    .collect(),
            };
            let start = Instant::now();
            app.merge(frame);
            app.pump();
            let mut first = None;
            loop {
                app.poll();
                if first.is_none() && app.rows.iter().any(|r| r.result.is_some()) {
                    first = Some(start.elapsed());
                }
                if app.rows.iter().all(|r| r.result.is_some()) {
                    break;
                }
                assert!(
                    start.elapsed().as_secs() < 60,
                    "batch {round} timed out, {} complete, {} jobs active, {} slots",
                    app.rows.iter().filter(|r| r.result.is_some()).count(),
                    app.rows.iter().filter(|r| r.job.is_some()).count(),
                    app.engine.capacity(),
                );
                thread::sleep(Duration::from_millis(2));
            }
            let spent = start.elapsed();
            assert!(app.rows.iter().all(|r| r
                .translated()
                .is_some_and(|s| s.chars().any(|c| ('\u{3400}'..='\u{9fff}').contains(&c)))));
            eprintln!(
                "batch {round}: first {:?}, complete {spent:?} ({} rows)",
                first.unwrap(),
                app.rows.len()
            );
        }
        app.shutdown();
    }
}
