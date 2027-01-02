use super::*;
use model::Mode;

// Compare the cost of toggling one row with a fixed 24-message document.
#[test]
#[ignore = "manual native RichEdit benchmark"]
fn benchmark_row_updates() {
    unsafe {
        assert!(!LoadLibraryW(w!("Msftedit.dll")).is_null());
        let parent = CreateWindowExW(
            WS_EX_NOACTIVATE,
            w!("STATIC"),
            null(),
            WS_POPUP,
            -28000,
            -28000,
            780,
            950,
            null_mut(),
            null_mut(),
            null_mut(),
            null(),
        );
        assert!(!parent.is_null());
        let hwnd = CreateWindowExW(
            0,
            w!("RichEdit50W"),
            null(),
            WS_CHILD
                | WS_VISIBLE
                | WS_VSCROLL
                | (ES_READONLY | ES_MULTILINE | ES_AUTOVSCROLL) as u32,
            0,
            0,
            780,
            950,
            parent,
            null_mut(),
            null_mut(),
            null(),
        );
        assert!(!hwnd.is_null());
        SendMessageW(hwnd, EM_SETUNDOLIMIT, 0, 0);
        let mut state = Model::new(true);
        for _ in 1..6 {
            state.rows.extend(Model::new(true).rows);
        }
        for (i, r) in state.rows.iter_mut().enumerate() {
            r.msg.id = i.to_string();
        }
        let mut doc = Document::new(&state);
        doc.render(hwnd, true, 18, None);
        let mut elapsed = Vec::new();
        for i in 0..110 {
            let t = Instant::now();
            state.flip("12");
            let next = Document::new(&state);
            next.render(hwnd, false, 18, Some(&doc));
            doc = next;
            if i >= 10 {
                elapsed.push(t.elapsed().as_micros());
            }
            let mut buf = [0u16; 4096];
            let n = SendMessageW(hwnd, WM_GETTEXT, buf.len(), buf.as_mut_ptr() as isize);
            let s = String::from_utf16_lossy(&buf[..n as usize]);
            assert_eq!(s.matches("¡Hola!").count(), usize::from(i % 2 == 0));
            assert_eq!(s.matches("你好嗎？").count(), 6);
        }
        elapsed.sort_unstable();
        eprintln!(
            "24 rows, 100 changes: median {} us, p95 {} us",
            elapsed[50], elapsed[95]
        );
        DestroyWindow(parent);
    }
}

#[test]
fn expand_either_language_for_one_message() {
    for (mode, expand, collapse) in [
        (Mode::Original, "顯示譯文", "收起譯文"),
        (Mode::Translation, "顯示原文", "收起原文"),
    ] {
        let mut app = Model::new(true);
        app.prefs.mode = mode;
        assert_eq!(app.rows[0].action(mode, app.prefs.ui_language), expand);
        app.flip("0");
        assert_eq!(app.rows[0].display(mode), Mode::Both);
        assert_eq!(app.rows[0].action(mode, app.prefs.ui_language), collapse);
        assert_eq!(app.prefs.mode, mode);
        assert!(app.rows[1..].iter().all(|row| row.view.is_none()));
        app.flip("0");
        assert_eq!(app.rows[0].display(mode), mode);
        assert_eq!(app.rows[0].action(mode, app.prefs.ui_language), expand);
    }
    let mut app = Model::new(true);
    app.prefs.mode = Mode::Both;
    assert_eq!(
        app.rows[0].action(Mode::Both, app.prefs.ui_language),
        "收起原文"
    );
    app.flip("0");
    assert_eq!(
        app.rows[0].action(Mode::Both, app.prefs.ui_language),
        "顯示原文"
    );
    app.flip("0");
    assert_eq!(app.rows[0].view, None);
}

#[test]
#[ignore = "requires the installed offline translation engine"]
fn installed_languages() {
    use crate::language::Language::*;
    let engine = engine::Engine::new();
    for (src, target, keyword) in [
        (
            "¡Hola! ¿Jugamos mañana a las ocho?",
            TraditionalChinese,
            "明天",
        ),
        ("我們明天一起玩吧。", Japanese, "明日"),
        ("明日の午後に会いましょう。", English, "tomorrow"),
        ("우리 내일 같이 놀까요?", Spanish, "mañana"),
        ("Let's meet tomorrow afternoon.", Korean, "내일"),
    ] {
        let text = translate::run_to(src, target, &|| false, |s, source| {
            engine.translate(s, source, target, &|| false)
        })
        .unwrap();
        eprintln!("{src} → {text}");
        assert!(text.to_lowercase().contains(keyword));
    }
    engine.stop();
}

#[test]
#[ignore = "uses the installed model with a synthetic reply and chat translation disabled"]
fn installed_draft_languages() {
    use Language::*;
    let mut app = Model::new(true);
    app.rows.clear();
    app.toggle();
    app.sample = false; // No Discord reader was started for the synthetic session.
    app.set_draft_target(English);
    app.set_draft("我們明天一起玩吧。\r\n@Kai".into());
    for (target, keyword) in [
        (English, "tomorrow"),
        (Spanish, "mañana"),
        (Japanese, "明日"),
        (Korean, "내일"),
        (TraditionalChinese, "明天"),
    ] {
        app.set_draft_target(target);
        let start = Instant::now();
        while app.draft_result().is_none() && start.elapsed() < Duration::from_secs(60) {
            std::thread::sleep(Duration::from_millis(20));
            app.poll();
        }
        let result = app.draft_result().expect("draft timeout").as_ref().unwrap();
        eprintln!("{} → {result:?}", target.code());
        assert!(result.to_lowercase().contains(keyword) && result.ends_with("\r\n@Kai"));
        assert_eq!(app.prefs.target, TraditionalChinese);
        assert!(!app.prefs.auto && app.rows.is_empty());
    }
    app.shutdown();
}

#[test]
#[ignore = "synthetic multilingual messages using the installed local model"]
fn installed_mixed_messages() {
    use Language::TraditionalChinese;
    let engine = engine::Engine::new();
    let foreign = regex::Regex::new(r"[a-zA-Z가-힣ぁ-んァ-ヺ]").unwrap();
    for (input, preserved) in [
        (
            "立入禁止。関係者以外立入禁止！",
            "禁止進入。非相關人員禁止進入！",
        ),
        (
            "明天一起吃飯嗎？ Can you book a table? ¿Cuántas personas vienen? 저는 두 명이에요.",
            "明天一起吃飯嗎？",
        ),
        (
            "大家好！Let's meet at 8. 明日もよろしく！ Gracias por venir. 감사합니다!",
            "8",
        ),
        ("大家好 こんにちは 안녕하세요 Hello gracias", "大家好"),
        ("這是原本的問句嗎？ 本日20時配信開始", "今天 20 點開始直播"),
        ("明日午後八時集合、遅刻厳禁", "集合"),
    ] {
        let answer = translate::run_to(input, TraditionalChinese, &|| false, |s, lang| {
            engine.translate(s, lang, TraditionalChinese, &|| false)
        })
        .unwrap();
        eprintln!("{input} → {answer}");
        assert!(answer.contains(preserved) && !foreign.is_match(&answer));
        if input.contains("두 명") {
            assert!(answer.contains("兩人"));
        }
    }
    engine.stop();
}

#[test]
#[ignore = "needs a visible Discord conversation; reports counts only"]
fn installed_discord() {
    let mut app = Model::new(false);
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(60) {
        app.poll();
        if !app.rows.is_empty() && app.rows.iter().all(|r| r.result.is_some()) {
            let good = app.rows.iter().filter(|r| r.translated().is_some()).count();
            let changed = app
                .rows
                .iter()
                .filter(|r| r.translated().is_some_and(|s| s != r.msg.body))
                .count();
            eprintln!(
                "Visible {}, completed {}, changed {}",
                app.rows.len(),
                good,
                changed
            );
            assert_eq!(app.rows.len(), good);
            app.shutdown();
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("no completed frame");
}

#[test]
#[ignore = "render synthetic GPU cards to off-screen BMPs for visual inspection"]
fn preview_gpu_cards() {
    use crate::{engine::GpuInfo, telemetry::Reading};
    use std::{env, fs};

    let dir = env::temp_dir().join("DiscordZhTW-copytests");
    fs::create_dir_all(&dir).unwrap();
    let gpu = |index, series| GpuInfo {
        index,
        uuid: format!("sample-{index}"),
        name: format!("NVIDIA GeForce RTX {series} Ti"),
        ..Default::default()
    };
    let cards = [gpu(0, 5060), gpu(1, 5060), gpu(2, 5070)];
    for (width, dpi, indices, file) in [
        (809, 96, &[0][..], "cards-one-809.bmp"),
        (809, 96, &[0, 1][..], "cards-pair-809.bmp"),
        (809, 96, &[0, 2][..], "cards-mixed-809.bmp"),
        (350, 96, &[0, 2][..], "cards-mixed-350.bmp"),
        (350, 120, &[0][..], "cards-one-350-120dpi.bmp"),
        (350, 144, &[0][..], "cards-one-350-144dpi.bmp"),
        (392, 96, &[0][..], "cards-one-392-96dpi.bmp"),
        (500, 96, &[0][..], "cards-one-500-96dpi.bmp"),
        (700, 120, &[0, 2][..], "cards-mixed-700-120dpi.bmp"),
        (810, 144, &[0, 2][..], "cards-mixed-810-144dpi.bmp"),
        (440, 96, &[0][..], "cards-one-440-96dpi.bmp"),
        (510, 96, &[0][..], "cards-one-510-96dpi.bmp"),
        (620, 96, &[0][..], "cards-one-620-96dpi.bmp"),
        (350, 192, &[0][..], "cards-one-350-192dpi.bmp"),
    ] {
        let layout = Layout {
            dpi,
            width,
            height: 650,
        };
        let cpu = layout.stats_area(0);
        assert_eq!(cpu.bottom - cpu.top, 0, "CPU should not reserve card space");
        let active: Vec<_> = indices.iter().map(|&i: &usize| cards[i].clone()).collect();
        let readings: Vec<_> = active
            .iter()
            .enumerate()
            .rev()
            .map(|(i, card)| Reading {
                uuid: card.uuid.clone(),
                usage: Some(if i == 0 { 100 } else { 7 }),
                used_mib: Some(if i == 0 { 16_384 } else { 10_235 }),
                total_mib: Some(16_384),
            })
            .collect();
        let r = layout.stats_area(active.len());
        let pixel_width = r.right - r.left;
        let pixel_height = r.bottom - r.top;
        assert_eq!(
            (r.left, r.top, pixel_width),
            (0, layout.px(layout.stats_top()), layout.px(width))
        );
        assert!(pixel_height > 0);

        let draw = |readings: &[Reading]| {
            render_bitmap(r, dpi, |dc| unsafe {
                layout.paint_stats(dc, &active, readings, None, Language::TraditionalChinese);
            })
        };
        let bmp = draw(&readings);
        // Removing either card's telemetry must change the rendered image.
        for excluded in &readings {
            let remaining: Vec<_> = readings
                .iter()
                .filter(|r| r.uuid != excluded.uuid)
                .cloned()
                .collect();
            assert!(
                draw(&remaining) != bmp,
                "{file} missing telemetry for {}",
                excluded.uuid
            );
        }
        let path = dir.join(file);
        fs::write(&path, bmp).unwrap();
        eprintln!("{}", path.display());
    }
}

fn render_bitmap(r: RECT, dpi: i32, render: impl FnOnce(HDC)) -> Vec<u8> {
    let pixel_width = r.right - r.left;
    let pixel_height = r.bottom - r.top;
    // A 24-bit bottom-up DIB stores the exact BMP bytes, including row padding.
    let stride = (pixel_width as usize * 3 + 3) & !3;
    let len = stride * pixel_height as usize;
    let mut info = BITMAPINFO::default();
    let h = &mut info.bmiHeader;
    h.biSize = size_of::<BITMAPINFOHEADER>() as u32;
    h.biWidth = pixel_width;
    h.biHeight = pixel_height;
    h.biPlanes = 1;
    h.biBitCount = 24;
    h.biSizeImage = len as u32;
    h.biXPelsPerMeter = (dpi * 10_000 + 127) / 254;
    h.biYPelsPerMeter = h.biXPelsPerMeter;
    let mut bmp = vec![0u8; 54 + len];
    bmp[..2].copy_from_slice(b"BM");
    bmp[2..6].copy_from_slice(&(54 + len as u32).to_le_bytes());
    bmp[10..14].copy_from_slice(&54u32.to_le_bytes());
    unsafe {
        let dc = CreateCompatibleDC(null_mut());
        assert!(!dc.is_null());
        let mut data = null_mut();
        let dib = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut data, null_mut(), 0);
        assert!(!dib.is_null() && !data.is_null());
        let old = SelectObject(dc, dib);
        std::ptr::write_bytes(data.cast::<u8>(), 0, len);
        SetViewportOrgEx(dc, -r.left, -r.top, null_mut());
        SetBkMode(dc, TRANSPARENT as i32);
        render(dc);
        GdiFlush();
        std::ptr::copy_nonoverlapping(
            std::ptr::addr_of!(info.bmiHeader).cast::<u8>(),
            bmp[14..54].as_mut_ptr(),
            40,
        );
        std::ptr::copy_nonoverlapping(data.cast::<u8>(), bmp[54..].as_mut_ptr(), len);

        SelectObject(dc, old);
        DeleteObject(dib);
        DeleteDC(dc);
    }
    assert!(bmp[54..].iter().any(|&b| b != 0), "empty preview");
    bmp
}

#[test]
#[ignore = "render all interface languages with synthetic data for visual inspection"]
fn preview_ui_languages() {
    use crate::{
        engine::{DeviceMode, GpuInfo},
        telemetry::Reading,
    };
    let dir = std::env::temp_dir().join("DiscordZhTW-copytests");
    std::fs::create_dir_all(&dir).unwrap();
    let mut model = Model::new(true);
    model.device_mode = DeviceMode::Gpu;
    model.rows.clear();
    model.active_gpus = vec![GpuInfo {
        index: 1,
        name: "NVIDIA GeForce RTX 5060 Ti".into(),
        uuid: "sample".into(),
        ..Default::default()
    }];
    let gpu = [Reading {
        uuid: "sample".into(),
        usage: Some(42),
        used_mib: Some(6516),
        total_mib: Some(16311),
    }];
    for (width, dpi) in [
        (350, 96),
        (397, 96),
        (430, 96),
        (510, 120),
        (516, 96),
        (560, 96),
        (667, 144),
        (809, 96),
        (809, 120),
        (809, 144),
        (809, 192),
    ] {
        let layout = Layout {
            width,
            height: 510,
            dpi,
        };
        let r = RECT {
            left: 0,
            top: 0,
            right: layout.px(width),
            bottom: layout.px(layout.height),
        };
        for ui in Language::ALL {
            model.prefs.ui_language = ui;
            let bmp = render_bitmap(r, dpi, |dc| unsafe {
                layout.paint_contents(
                    dc,
                    &model,
                    &gpu,
                    None,
                    None,
                    crate::chrome::DraftState::Empty,
                );
            });
            std::fs::write(dir.join(format!("ui-{}-{width}-{dpi}.bmp", ui.code())), bmp).unwrap();
        }
    }
}
