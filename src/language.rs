#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Language {
    TraditionalChinese,
    Japanese,
    English,
    Spanish,
    Korean,
}

impl Language {
    pub const ALL: [Self; 5] = [
        Self::TraditionalChinese,
        Self::Japanese,
        Self::English,
        Self::Spanish,
        Self::Korean,
    ];
    pub fn code(self) -> &'static str {
        match self {
            Self::TraditionalChinese => "zh-TW",
            Self::Japanese => "ja",
            Self::English => "en",
            Self::Spanish => "es",
            Self::Korean => "ko",
        }
    }
    pub fn from_code(code: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|l| l.code() == code)
            .unwrap_or(Self::TraditionalChinese)
    }
    // Keep the same order as ALL for every set of interface strings.
    pub fn pick(
        self,
        zh: &'static str,
        ja: &'static str,
        en: &'static str,
        es: &'static str,
        ko: &'static str,
    ) -> &'static str {
        match self {
            Self::TraditionalChinese => zh,
            Self::Japanese => ja,
            Self::English => en,
            Self::Spanish => es,
            Self::Korean => ko,
        }
    }
    pub fn title(self) -> &'static str {
        self.pick(
            "Discord 繁中翻譯",
            "Discord 翻訳",
            "Discord Translator",
            "Traductor de Discord",
            "Discord 번역기",
        )
    }
    pub fn ui_label(self) -> &'static str {
        self.pick(
            "介面語言",
            "表示言語",
            "UI language",
            "Idioma de la app",
            "인터페이스 언어",
        )
    }
    pub fn target_label(self, outgoing: bool) -> &'static str {
        if outgoing {
            return self.pick(
                "對方看 · 我的回覆",
                "相手用 · 自分の返信",
                "Reply language",
                "Idioma de mis respuestas",
                "상대방용 · 답장 언어",
            );
        }
        self.pick(
            "我看 · 收到的訊息",
            "自分用 · 受信メッセージ",
            "Reading language",
            "Idioma de lectura",
            "나에게 표시할 언어",
        )
    }
    // The language being named, and the UI in which to name it, are independent.
    pub fn name(self, ui: Self) -> &'static str {
        match self {
            Self::TraditionalChinese => ui.pick(
                "繁體中文",
                "中国語（繁体字）",
                "Traditional Chinese",
                "Chino tradicional",
                "중국어 번체",
            ),
            Self::Japanese => ui.pick("日文", "日本語", "Japanese", "Japonés", "일본어"),
            Self::English => ui.pick("英文", "英語", "English", "Inglés", "영어"),
            Self::Spanish => ui.pick("西班牙文", "スペイン語", "Spanish", "Español", "스페인어"),
            Self::Korean => ui.pick("韓文", "韓国語", "Korean", "Coreano", "한국어"),
        }
    }
    pub fn native_name(self) -> &'static str {
        self.name(self)
    }
    pub fn menu_option(self, ui: Self, interface: bool) -> String {
        let local = self.name(ui);
        let native = self.native_name();
        if local == native {
            native.to_owned()
        } else if interface {
            format!("{native}  ·  {local}")
        } else {
            format!("{local}  ·  {native}")
        }
    }
    pub fn target_button(self, ui: Self, compact: bool, outgoing: bool) -> String {
        let label = if compact && self == Self::TraditionalChinese {
            ui.pick("繁體中文", "繁体字", "zh-TW", "zh-TW", "번체")
        } else {
            self.name(ui)
        };
        let role = if outgoing {
            ui.pick("對方看", "相手用", "Reply", "Escribir", "답장")
        } else {
            ui.pick("我看", "自分用", "Read", "Leer", "읽기")
        };
        format!("{role}  ·  {label} ▾")
    }
    pub fn prompt(self) -> &'static str {
        match self {
            Self::TraditionalChinese => "繁體中文（台灣）",
            Self::Japanese => "日語（日本語）",
            Self::English => "英文（English）",
            Self::Spanish => "西班牙語（Español）",
            Self::Korean => "韓語（한국어）",
        }
    }
}

#[test]
fn preference_round_trip() {
    for lang in Language::ALL {
        assert_eq!(Language::from_code(lang.code()), lang);
    }
    assert_eq!(Language::from_code(""), Language::TraditionalChinese);
}

#[test]
fn language_choices_are_recognizable_in_every_interface() {
    for ui in Language::ALL {
        for lang in Language::ALL {
            assert!(lang.menu_option(ui, true).starts_with(lang.native_name()));
            assert!(lang.menu_option(ui, false).starts_with(lang.name(ui)));
        }
    }
}
