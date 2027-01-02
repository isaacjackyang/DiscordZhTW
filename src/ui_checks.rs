use crate::{access, language::Language, open_window, select, selection, UI};
use std::collections::HashSet;
use windows_sys::Win32::{
    Foundation::HWND,
    UI::WindowsAndMessaging::{GetWindowTextW, SendMessageW, WM_CLOSE},
};

struct Sample(HWND);

#[test]
fn language_menus_mark_only_their_own_choice() {
    use crate::{chrome::Action, language_menu, model::Model};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DestroyMenu, GetMenuItemCount, GetMenuState, MF_BYCOMMAND, MF_CHECKED,
    };
    let mut prefs = Model::new(true).prefs;
    for ui in Language::ALL {
        prefs.ui_language = ui;
        for (index, target) in Language::ALL.into_iter().enumerate() {
            prefs.target = target;
            prefs.draft_target = Language::ALL[(index + 1) % Language::ALL.len()];
            for (action, expected) in [
                (Action::UiLanguage, ui),
                (Action::Target, target),
                (Action::DraftTarget, prefs.draft_target),
            ] {
                unsafe {
                    let menu = language_menu(action, &prefs).unwrap();
                    assert_eq!(GetMenuItemCount(menu), 2 + Language::ALL.len() as i32);
                    for (i, lang) in Language::ALL.into_iter().enumerate() {
                        let state = GetMenuState(menu, i as u32 + 1, MF_BYCOMMAND);
                        assert_ne!(state, u32::MAX);
                        assert_eq!(state & MF_CHECKED != 0, lang == expected);
                    }
                    DestroyMenu(menu);
                }
            }
        }
    }
}

impl Drop for Sample {
    fn drop(&mut self) {
        unsafe { SendMessageW(self.0, WM_CLOSE, 0, 0) };
        UI.with(|slot| slot.borrow_mut().take());
    }
}

unsafe fn text(hwnd: HWND) -> String {
    let mut buf = [0u16; 4096];
    let len = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
    assert!(len > 0);
    String::from_utf16_lossy(&buf[..len as usize])
}

#[test]
fn ui_language_preserves_native_cross_message_selection() {
    unsafe {
        let output = std::env::temp_dir().join("DiscordZhTW-ui-sample.txt");
        let sample = Sample(open_window(Some(output)).unwrap().unwrap());
        access(|app| {
            let target = app.model.prefs.target;
            let first = app.doc.paragraph(0);
            let second = app.doc.paragraph(first.end + 1);
            let range = first.start + 1..second.end - 1;
            let expected = app.doc.extract(range.clone(), false);
            assert_eq!(expected.lines().count(), 2);
            select(app.edit, range.clone());

            let initial_title = text(sample.0);
            let initial_text = text(app.edit);
            let mut titles = HashSet::new();
            let mut labels = HashSet::new();
            for lang in Language::ALL
                .into_iter()
                .chain([Language::TraditionalChinese])
            {
                app.set_ui_language(lang);
                assert_eq!(app.model.prefs.ui_language, lang);
                assert_eq!(app.model.prefs.target, target);
                let label = app.doc.action(0).unwrap().1;
                assert!(!label.is_empty() && text(app.edit).contains(label));
                labels.insert(label.to_owned());
                titles.insert(text(sample.0));
                assert_eq!(app.doc.extract(selection(app.edit), false), expected);
            }
            assert_eq!(titles.len(), Language::ALL.len());
            assert_eq!(labels.len(), Language::ALL.len());
            assert_eq!(text(sample.0), initial_title);
            assert_eq!(text(app.edit), initial_text);
            assert_eq!(selection(app.edit), range);
        })
        .unwrap();
    }
}
