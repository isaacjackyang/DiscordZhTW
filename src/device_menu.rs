use crate::{
    chrome::{Action, Layout},
    engine::{list_gpus, DeviceChoice, GpuInfo, MIN_GPU_MIB},
    language::Language,
    model::Model,
    wide,
};
use std::{
    ptr::null,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::HWND, Graphics::Gdi::ClientToScreen, UI::WindowsAndMessaging::*,
};

pub fn short_name(name: &str) -> &str {
    let name = name.strip_prefix("NVIDIA ").unwrap_or(name);
    name.strip_prefix("GeForce ").unwrap_or(name)
}

fn title(gpu: &GpuInfo) -> String {
    format!("GPU {}  {}", gpu.index, short_name(&gpu.name))
}

struct Item {
    label: String,
    ids: Vec<String>,
}

fn items(cards: &[GpuInfo], dual: bool, lang: Language) -> Vec<Item> {
    let low_memory = lang.pick(
        "  （顯存不足）",
        "  （VRAM 不足）",
        "  (Not enough VRAM)",
        "  (VRAM insuficiente)",
        "  (VRAM 부족)",
    );
    let mut items = vec![Item {
        label: lang
            .pick(
                "自動選卡",
                "GPU を自動選択",
                "Select automatically",
                "Seleccionar automáticamente",
                "GPU 자동 선택",
            )
            .into(),
        ids: vec![],
    }];
    for (i, first) in cards.iter().enumerate() {
        if dual {
            for second in &cards[i + 1..] {
                if first.uuid == second.uuid {
                    continue;
                }
                let mut ids = vec![first.uuid.clone(), second.uuid.clone()];
                ids.sort_unstable();
                let mut label = format!("{}   +   {}", title(first), title(second));
                if first.free_mib.min(second.free_mib) < MIN_GPU_MIB {
                    label.push_str(low_memory);
                }
                items.push(Item { label, ids });
            }
        } else {
            let gib = first.free_mib as f64 / 1024.0;
            let free = match lang {
                Language::TraditionalChinese => format!("可用 {gib:.1} GiB"),
                Language::Japanese => format!("空き {gib:.1} GiB"),
                Language::English => format!("{gib:.1} GiB free"),
                Language::Spanish => format!("{gib:.1} GiB disponibles"),
                Language::Korean => format!("{gib:.1} GiB 사용 가능"),
            };
            let mut label = format!("{}    {free}", title(first));
            if first.free_mib < MIN_GPU_MIB {
                label.push_str(low_memory);
            }
            items.push(Item {
                label,
                ids: vec![first.uuid.clone()],
            });
        }
    }
    items
}

// Never run nvidia-smi on the message loop. The engine probes again after
// releasing the previous model, so these figures are informational only.
pub struct Inventory {
    cards: Vec<GpuInfo>,
    probe: Option<JoinHandle<Vec<GpuInfo>>>,
    last_scan: Instant,
}

impl Inventory {
    pub fn new() -> Self {
        Self {
            cards: vec![],
            probe: Some(thread::spawn(list_gpus)),
            last_scan: Instant::now(),
        }
    }

    pub fn refresh(&mut self) {
        if self.probe.as_ref().is_some_and(JoinHandle::is_finished) {
            let cards = self.probe.take().unwrap().join().unwrap_or_default();
            self.cards = cards;
        }
        if self.probe.is_none() && self.last_scan.elapsed() > Duration::from_secs(10) {
            self.last_scan = Instant::now();
            self.probe = Some(thread::spawn(list_gpus));
        }
    }

    pub unsafe fn choose(
        &mut self,
        hwnd: HWND,
        model: &Model,
        action: Action,
    ) -> Option<(DeviceChoice, Vec<String>)> {
        self.refresh();
        let mut point = Layout::get(hwnd).device_anchor(action, model.active_gpus.len())?;
        ClientToScreen(hwnd, &mut point);
        let root = CreatePopupMenu();
        if root.is_null() {
            return None;
        }
        let mut commands = Vec::new();
        let check = |on| if on { MF_CHECKED } else { 0 };
        let lang = model.prefs.ui_language;
        use DeviceChoice::*;
        for (mode, label) in [
            (
                Auto,
                lang.pick("自動模式", "自動", "Automatic", "Automático", "자동"),
            ),
            (
                Cpu,
                lang.pick("純 CPU", "CPU のみ", "CPU only", "Solo CPU", "CPU 전용"),
            ),
            (
                SingleGpu,
                lang.pick("單 GPU", "GPU 1 枚", "Single GPU", "Una GPU", "GPU 1개"),
            ),
            (
                DualGpu,
                lang.pick("雙 GPU", "GPU 2 枚", "Dual GPU", "Dos GPU", "GPU 2개"),
            ),
        ] {
            let flag = check(model.device_choice == mode);
            if matches!(mode, Auto | Cpu) {
                commands.push((mode, vec![]));
                AppendMenuW(root, flag, commands.len(), wide(label).as_ptr());
                continue;
            }
            let sub = CreatePopupMenu();
            if sub.is_null() {
                continue;
            }
            let selected = model.prefs.gpu_ids(mode);
            let mut found = false;
            let options = items(&self.cards, mode == DualGpu, lang);
            let missing = options.len() == 1;
            for (n, item) in options.into_iter().enumerate() {
                if n == 1 {
                    AppendMenuW(sub, MF_SEPARATOR, 0, null());
                }
                let chosen = item.ids == selected;
                found |= chosen;
                commands.push((mode, item.ids));
                AppendMenuW(
                    sub,
                    check(chosen),
                    commands.len(),
                    wide(&item.label.replace('&', "&&")).as_ptr(),
                );
            }
            if !found || missing {
                let status = if self.cards.is_empty() && self.probe.is_some() {
                    lang.pick(
                        "正在偵測顯卡，請稍後重開選單",
                        "GPU を検出中です。しばらくしてからメニューを開き直してください",
                        "Detecting GPUs. Reopen the menu in a moment.",
                        "Buscando GPU. Vuelve a abrir el menú en unos segundos.",
                        "GPU 검색 중입니다. 잠시 후 메뉴를 다시 열어 주세요.",
                    )
                } else if !found {
                    lang.pick(
                        "先前選擇的顯卡未連接",
                        "前回選択した GPU が接続されていません",
                        "A previously selected GPU is disconnected",
                        "Una GPU seleccionada anteriormente está desconectada",
                        "이전에 선택한 GPU가 연결되어 있지 않습니다",
                    )
                } else if self.cards.is_empty() {
                    lang.pick(
                        "未偵測到 NVIDIA 顯卡",
                        "NVIDIA GPU が見つかりません",
                        "No NVIDIA GPU detected",
                        "No se detectó ninguna GPU NVIDIA",
                        "NVIDIA GPU를 찾을 수 없습니다",
                    )
                } else {
                    lang.pick(
                        "需要兩張不同的顯卡",
                        "GPU が 2 枚必要です",
                        "Two separate GPUs are required",
                        "Se necesitan dos GPU distintas",
                        "GPU가 2개 필요합니다",
                    )
                };
                AppendMenuW(sub, MF_GRAYED | check(!found), 0, wide(status).as_ptr());
            }
            if AppendMenuW(root, flag | MF_POPUP, sub as usize, wide(label).as_ptr()) == 0 {
                DestroyMenu(sub);
            }
        }
        let picked = TrackPopupMenu(
            root,
            TPM_RETURNCMD | TPM_RIGHTALIGN,
            point.x,
            point.y,
            0,
            hwnd,
            null(),
        );
        // DestroyMenu also frees all attached submenus.
        DestroyMenu(root);
        let index = (picked as usize).checked_sub(1)?;
        commands.into_iter().nth(index)
    }
}

#[test]
fn distinct_cards_and_pairs_include_low_memory_options() {
    let cards: Vec<_> = (0..4)
        .map(|index| GpuInfo {
            index,
            uuid: format!("GPU-{}", 4 - index),
            name: "NVIDIA GeForce RTX 5060 Ti".into(),
            free_mib: if index == 3 { 1100 } else { 10000 },
            ..Default::default()
        })
        .collect();
    let singles = items(&cards, false, Language::TraditionalChinese);
    assert_eq!(singles.len(), 5);
    assert!(singles[1].label.starts_with("GPU 0  RTX 5060 Ti"));
    assert_ne!(singles[1].ids, singles[2].ids);
    let pairs = items(&cards, true, Language::TraditionalChinese);
    assert!(pairs[0].ids.is_empty());
    assert_eq!(pairs.len(), 7);
    assert_eq!(pairs[1].ids, ["GPU-3", "GPU-4"]);
    assert_eq!(
        pairs
            .iter()
            .filter(|i| i.label.contains("顯存不足"))
            .count(),
        3
    );
    assert_eq!(
        pairs
            .iter()
            .skip(1)
            .map(|i| &i.ids)
            .collect::<std::collections::HashSet<_>>()
            .len(),
        6
    );
}

#[test]
fn localized_choices_keep_physical_gpu_ids() {
    let cards = [0, 1].map(|index| GpuInfo {
        index,
        uuid: format!("GPU-{index}"),
        name: "NVIDIA GeForce RTX 5060 Ti".into(),
        free_mib: 1024,
        ..Default::default()
    });
    for (lang, auto, free, warning) in [
        (
            Language::TraditionalChinese,
            "自動選卡",
            "可用 1.0 GiB",
            "顯存不足",
        ),
        (
            Language::Japanese,
            "GPU を自動選択",
            "空き 1.0 GiB",
            "VRAM 不足",
        ),
        (
            Language::English,
            "Select automatically",
            "1.0 GiB free",
            "Not enough VRAM",
        ),
        (
            Language::Spanish,
            "Seleccionar automáticamente",
            "1.0 GiB disponibles",
            "VRAM insuficiente",
        ),
        (
            Language::Korean,
            "GPU 자동 선택",
            "1.0 GiB 사용 가능",
            "VRAM 부족",
        ),
    ] {
        let single = items(&cards, false, lang);
        assert_eq!(single[0].label, auto);
        assert!(single[1].label.contains(free));
        assert!(single[1].label.contains(warning));
        assert_eq!(single[1].ids, ["GPU-0"]);
        let dual = items(&cards, true, lang);
        assert!(dual[1].label.contains(warning));
        assert_eq!(dual[1].ids, ["GPU-0", "GPU-1"]);
    }
}
