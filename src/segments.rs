//! Find language changes at phrase boundaries, not at every script change.
//! This keeps Japanese kanji and kana together, along with names, units and model numbers.
use crate::{kanji, language::Language};
use regex::Regex;
use std::{borrow::Cow, sync::LazyLock};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    Neutral,
    Chinese,
    Kanji,
    Japanese,
    Korean,
    English,
    Spanish,
    Latin,
    Mixed,
    Other,
}

pub(crate) fn han(ch: char) -> bool {
    matches!(ch as u32, 0x3400..=0x9fff | 0xf900..=0xfaff | 0x20000..=0x323af)
}

// Keep any brackets, emoji, punctuation etc. outside a whole-phrase translation.
fn core(text: &str) -> &str {
    text.trim_matches(|ch: char| !ch.is_alphanumeric())
}

pub(crate) fn fixed(text: &str, source: Source) -> Option<(&str, Cow<'static, str>, &str)> {
    if !matches!(source, Source::Kanji | Source::Korean | Source::Spanish) {
        return None;
    }
    let key = core(text);
    let value = match source {
        Source::Kanji => kanji::translation(key)
            .map(Cow::Borrowed)
            .or_else(|| kanji::schedule(key).map(Cow::Owned))?,
        Source::Korean => Cow::Owned(group_size(key)?),
        Source::Spanish if key.eq_ignore_ascii_case("hasta mañana") => Cow::Borrowed("明天見"),
        Source::Spanish if key.eq_ignore_ascii_case("gracias por venir") => {
            Cow::Borrowed("謝謝你來參加")
        }
        _ => return None,
    };
    let (before, after) = text.split_once(key)?;
    let prefix = if source == Source::Spanish {
        before.trim_end_matches('¡')
    } else {
        before
    };
    Some((prefix, value, after))
}

// In party-size replies the model sometimes changes the count or interprets
// a single speaker as multiple people. Only match complete headcount phrases.
fn group_size(text: &str) -> Option<String> {
    static HEADCOUNT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"^(저는|전|저희는|저희|우리는|우리|우리 팀은|저희 팀은)\s*",
            r"(한|두|세|네|다섯|여섯|일곱|여덟|아홉|열|[0-9]{1,3})\s*",
            r"명(?:이에요|입니다|이야|이요|이다)$"
        ))
        .unwrap()
    });
    let parts = HEADCOUNT.captures(text)?;
    let subject = match &parts[1] {
        "저는" | "전" => "我這邊",
        "우리 팀은" | "저희 팀은" => "我們隊上",
        _ => "我們",
    };
    let number = match &parts[2] {
        "한" => "一",
        "두" => "兩",
        "세" => "三",
        "네" => "四",
        "다섯" => "五",
        "여섯" => "六",
        "일곱" => "七",
        "여덟" => "八",
        "아홉" => "九",
        "열" => "十",
        digits => digits,
    };
    Some(format!("{subject}有{number}人"))
}

// Only use lexical evidence to separate languages, never to skip translating
// arbitrary Latin text. Unclear fragments stay attached to their neighbours.
fn latin(text: &str) -> Source {
    let mut es = text.contains(['¿', '¡']);
    let mut en = false;
    for word in text
        .split(|c: char| !c.is_alphabetic())
        .filter(|w| !w.is_empty())
    {
        match word.to_lowercase().as_str() {
            "hola" | "gracias" | "mañana" | "por" | "quiero" | "tengo" | "vamos" | "cómo"
            | "cuándo" | "dónde" | "días" | "estás" | "sí" | "también" | "donde" | "jugar"
            | "hoy" | "estoy" | "nos" | "vemos" | "hasta" | "luego" | "buenos" | "buenas"
            | "puedes" | "cuando" | "para" | "con" | "estamos" => es = true,
            "hi" | "hello" | "please" | "thanks" | "thank" | "you" | "your" | "the" | "we"
            | "they" | "are" | "today" | "tomorrow" | "now" | "later" | "see" | "meet" | "wait"
            | "let" | "join" | "ready" | "good" | "yes" | "where" | "when" | "what" | "can" => {
                en = true
            }
            _ => {}
        }
    }
    match (en, es) {
        (true, false) => Source::English,
        (false, true) => Source::Spanish,
        (true, true) => Source::Mixed,
        _ => Source::Latin,
    }
}

impl Source {
    pub(crate) fn of(text: &str) -> Self {
        const HAN: u8 = 1;
        const KANA: u8 = 2;
        const KOREAN: u8 = 4;
        const LATIN: u8 = 8;
        const OTHER: u8 = 16;
        const ZHUYIN: u8 = 32;
        let mut scripts = 0;
        for ch in text.chars().filter(|c| c.is_alphabetic()) {
            scripts |= match ch as u32 {
                0x3005 | 0x3006 => continue,
                0x3041..=0x309f | 0x30a1..=0x30ff | 0x31f0..=0x31ff | 0xff66..=0xff9f => KANA,
                0x1100..=0x11ff
                | 0x3130..=0x318f
                | 0xa960..=0xa97f
                | 0xac00..=0xd7ff
                | 0xffa0..=0xffdc => KOREAN,
                0x3100..=0x312f | 0x31a0..=0x31bf => ZHUYIN,
                0x41..=0x7a | 0xc0..=0x24f | 0x1e00..=0x1eff | 0xff21..=0xff5a => LATIN,
                _ if han(ch) => HAN,
                _ => OTHER,
            };
        }
        match scripts {
            0 => Self::Neutral,
            HAN if kanji::likely_japanese(core(text)) => Self::Kanji,
            HAN | ZHUYIN => Self::Chinese,
            KANA => Self::Japanese,
            KOREAN => Self::Korean,
            LATIN => latin(text),
            OTHER => Self::Other,
            n if n == (HAN | KANA) => Self::Japanese,
            n if n == (HAN | ZHUYIN) => Self::Chinese,
            _ => Self::Mixed,
        }
    }

    pub(crate) fn instruction(self, text: &str, target: Language) -> String {
        let language = target.prompt();
        if target == Language::TraditionalChinese
            && matches!(
                self,
                Self::English | Self::Spanish | Self::Korean | Self::Japanese
            )
            && !text.contains(|ch: char| ch.is_ascii_digit())
        {
            return format!(
                "请将下面这段话翻译成繁体中文，保持语气、数字和标点。只输出译文：\n\n{text}"
            );
        }
        let input = match self {
            Self::Kanji => "日文",
            Self::Mixed => return format!("請將以下多語訊息逐句翻譯成{language}，保留已是目標語言的內容、數字、網址及表情符號，不要省略任何一句。只輸出譯文：\n\n{text}"),
            _ => "文字",
        };
        format!("請將以下{input}翻譯成{language}，保留所有阿拉伯數字、網址、表情符號和換行。只輸出翻譯結果，不要額外解釋：\n\n{text}")
    }

    fn join(self, other: Self) -> Option<Self> {
        use Source::*;
        match (self, other) {
            (Neutral, b) => Some(b),
            (a, Neutral) => Some(a),
            (a, b) if a == b => Some(a),
            (English | Spanish, Latin) => Some(self),
            (Latin, English | Spanish) => Some(other),
            (Kanji, Japanese) | (Japanese, Kanji) => Some(Japanese),
            _ => None,
        }
    }
}

static BREAKS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"[。！？!?.,;:，；：｜|/／]+[」』】）》”’)\]"]*"#).unwrap());

/// Return exact slices. Join adjacent sentences in the same language so that a
/// monolingual message still costs one request. Never cut through decimals or times.
pub(crate) fn visit(
    text: &str,
    target: Language,
    mut consume: impl FnMut(&str, Source) -> Result<(), String>,
) -> Result<(), String> {
    let mut start = 0;
    let mut at = 0;
    let mut source = Source::Neutral;
    let mut literal = false;
    let boundaries = BREAKS
        .find_iter(text)
        .filter(|m| {
            let prev = text[..m.start()].chars().next_back();
            let next = text[m.end()..].chars().next();
            !(prev.is_some_and(char::is_numeric)
                && next.is_some_and(char::is_numeric)
                && matches!(m.as_str(), "." | "," | ":" | "：" | "/" | "／"))
        })
        .map(|m| m.end())
        .chain([text.len()]);
    for end in boundaries {
        if end == at {
            continue;
        }
        let part = &text[at..end];
        let next = Source::of(part);
        let is_fixed = target == Language::TraditionalChinese
            && (end < text.len() || at != 0)
            && fixed(part, next).is_some();
        let combined = source.join(next).filter(|_| !literal && !is_fixed);
        if let Some(merged) = combined {
            source = merged;
        } else {
            if start < at {
                inline(&text[start..at], source, &mut consume)?;
            }
            source = next;
            start = at;
        }
        literal = is_fixed;
        at = end;
    }
    if start < text.len() {
        inline(&text[start..], source, &mut consume)?;
    }
    Ok(())
}

// A space can separate greetings in different languages, but also names
// or product codes in a single sentence. Only split independent phrases.
fn clear_phrase(text: &str, source: Source) -> bool {
    match source {
        Source::Chinese => {
            let letters = text.chars().filter(|c| han(*c)).count();
            letters >= 2
                && (text.contains([
                    '你', '我', '您', '好', '謝', '谢', '嗎', '吗', '請', '请', '這', '这', '們',
                    '们',
                ]) || matches!(
                    core(text),
                    "早安" | "晚安" | "收到" | "再見" | "再见" | "沒問題" | "没问题"
                ))
        }
        Source::Kanji | Source::English | Source::Spanish => true,
        Source::Japanese | Source::Korean => {
            text.chars().filter(|c| c.is_alphabetic()).take(2).count() >= 2
        }
        _ => false,
    }
}

fn inline(
    text: &str,
    source: Source,
    consume: &mut impl FnMut(&str, Source) -> Result<(), String>,
) -> Result<(), String> {
    if !matches!(
        source,
        Source::Mixed | Source::Japanese | Source::Chinese | Source::Kanji
    ) || !text.trim().contains(char::is_whitespace)
        || (source == Source::Kanji && fixed(text, source).is_some())
    {
        return consume(text, source);
    }
    // Bound the number of jobs even for adversarial code-switching.
    static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\S+").unwrap());
    let mut groups = Vec::new();
    let mut start = 0;
    let mut kind = Source::Neutral;
    for word in WORD.find_iter(text) {
        let lang = Source::of(word.as_str());
        if let Some(merged) = kind.join(lang) {
            kind = merged;
            continue;
        }
        let phrase = &text[start..word.start()];
        if groups.len() >= 5 || !clear_phrase(phrase, kind) {
            return consume(text, source);
        }
        groups.push((phrase, kind));
        start = word.start();
        kind = lang;
    }
    if groups.is_empty() || !clear_phrase(&text[start..], kind) {
        return consume(text, source);
    }
    for (part, lang) in groups {
        consume(part, lang)?;
    }
    consume(&text[start..], kind)
}
