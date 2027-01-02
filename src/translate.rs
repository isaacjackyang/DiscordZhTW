use crate::{
    language::Language,
    segments::{self, han, Source},
};
use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

// Copy markup and line endings verbatim outside the model. This also keeps
// simplified characters in a URL, code span, display name or emoji untouched.
static PROTECTED: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)(?s:```.*?(?:```|\z))|``[^`\r\n]*``|`[^`\r\n]*`",
        r"|(?:[a-z][a-z0-9+.-]*://|www\.|discord\.gg/|discord(?:app)?\.com/)[^\s<>`，。！？、；：（）【】「」『』]+",
        r"|<(?:[@#:]|a:|t:|/)[^<>\r\n]+>|[\w.%+-]+@[\w.-]+\.[\w-]+|[@#][\w.-]+|:[\w+-]+:",
        r"|\r\n?|[\n\x0c\u{85}\u{2028}\u{2029}]",
    ))
    .unwrap()
});
static MODEL_BREAKS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\r\n?|[\n\x0c\u{85}\u{2028}\u{2029}]").unwrap());

#[cfg(test)]
fn run(
    input: &str,
    cancelled: &dyn Fn() -> bool,
    translate: impl Fn(&str) -> Result<String, String>,
) -> Result<String, String> {
    run_to(input, Language::TraditionalChinese, cancelled, |s, _| {
        translate(s)
    })
}

/// Returns the complete result only if every part can be handled without inference.
/// Use the same scanner as run_to, stopping as soon as a model call is needed.
pub fn local_only(input: &str, target: Language) -> Option<String> {
    run_to(input, target, &|| false, |_, _| Err(String::new())).ok()
}

pub fn run_to(
    input: &str,
    target: Language,
    cancelled: &dyn Fn() -> bool,
    translate: impl Fn(&str, Source) -> Result<String, String>,
) -> Result<String, String> {
    let check = || {
        if cancelled() {
            Err("已取消翻譯".to_owned())
        } else {
            Ok(())
        }
    };
    check()?;
    let mut result = String::with_capacity(input.len());
    let mut at = 0;
    // Ordinary short messages need no markup scanner, even on the first call.
    let protected = input
        .contains([
            '`', '.', ':', '<', '@', '#', '\r', '\n', '\x0c', '\u{85}', '\u{2028}', '\u{2029}',
        ])
        .then(|| PROTECTED.find_iter(input));
    for span in protected
        .into_iter()
        .flatten()
        .map(|m| m.range())
        .chain(std::iter::once(input.len()..input.len()))
    {
        check()?;
        let mut rest = &input[at..span.start];
        while !rest.is_empty() {
            check()?;
            let (chunk, remaining) = rest.split_at(chunk_end(rest));
            rest = remaining;
            segments::visit(chunk, target, |part, source| {
                check()?;
                let left = part.trim_start();
                if left.is_empty() {
                    result.push_str(part);
                    return Ok(());
                }
                let text = left.trim_end();
                result.push_str(&part[..part.len() - left.len()]);
                if target == Language::TraditionalChinese {
                    if let Some((prefix, translated, suffix)) = segments::fixed(text, source) {
                        result.push_str(prefix);
                        result.push_str(&translated);
                        result.push_str(if suffix == "." { "。" } else { suffix });
                        result.push_str(&left[text.len()..]);
                        return Ok(());
                    }
                }
                let inline;
                let answer;
                let output = if needs_model(text, source, target) {
                    answer = preserve_integer(text, translate(text, source)?);
                    check()?;
                    inline = MODEL_BREAKS.replace_all(answer.trim(), " ");
                    if inline.is_empty() {
                        return Err("翻譯結果不完整".to_owned());
                    }
                    inline.as_ref()
                } else {
                    text
                };
                if target == Language::TraditionalChinese {
                    if source != Source::Chinese && output.contains("准時") {
                        append_taiwan(&mut result, &output.replace("准時", "準時"));
                    } else {
                        append_taiwan(&mut result, output);
                    }
                } else {
                    result.push_str(output);
                }
                result.push_str(&left[text.len()..]);
                Ok(())
            })?;
        }
        at = span.end;
        result.push_str(&input[span]);
    }
    check()?;
    Ok(result)
}

// The small model can drop digits from an identifier (717 or 719 → 7).
// Restore a truncated run only when the two sides have a single integer.
// Leave abbreviated quantities like 1000 → 1千 alone.
// Multiple runs include dates, decimals, ranges, and grouped numbers.
fn preserve_integer(source: &str, mut output: String) -> String {
    fn single_run(s: &str) -> Option<&str> {
        let mut runs = s
            .split(|c: char| !c.is_ascii_digit())
            .filter(|s| !s.is_empty());
        let first = runs.next()?;
        runs.next().is_none().then_some(first)
    }
    if let Some(orig) = single_run(source).filter(|s| s.len() >= 3) {
        if let Some(short) = single_run(&output) {
            if orig.len() > short.len()
                && (orig.ends_with(short) || orig.starts_with(short))
                && orig.trim_end_matches('0') != short
                && !short.starts_with('0')
            {
                output = output.replacen(short, orig, 1);
            }
        }
    }
    output
}

// 700 UTF-16 units use at most 2100 UTF-8 bytes, leaving room for the prompt
// and response in a 4096-token slot. Never split a Unicode scalar.
fn chunk_end(text: &str) -> usize {
    let mut units = 0;
    let mut split = None;
    for (i, ch) in text.char_indices() {
        units += ch.len_utf16();
        if units > 700 {
            return split.unwrap_or(i);
        }
        if units > 350 && " \t.!?。！？；，、".contains(ch) {
            split = Some(i + ch.len_utf8());
        }
    }
    text.len()
}

fn needs_model(text: &str, source: Source, target: Language) -> bool {
    use Language::*;
    if source == Source::Neutral {
        return false;
    }
    match target {
        TraditionalChinese => source != Source::Chinese,
        Japanese => !matches!(source, Source::Japanese | Source::Kanji),
        Korean => source != Source::Korean,
        English | Spanish => !known_phrase(text, target),
    }
}

// Latin script alone is insufficient evidence of either language. Limit the
// fast path to entire familiar phrases, never a substring of a longer message.
fn known_phrase(text: &str, target: Language) -> bool {
    if text.len() > 80 {
        return false;
    }
    let phrase = text
        .trim_matches(|c: char| c.is_whitespace() || "!.?¡¿".contains(c))
        .to_lowercase();
    match target {
        Language::English => matches!(
            phrase.as_str(),
            "hello"
                | "hello world"
                | "hello everyone"
                | "good morning"
                | "good night"
                | "thanks"
                | "thank you"
                | "thank you very much"
                | "good luck"
                | "see you later"
        ),
        Language::Spanish => matches!(
            phrase.as_str(),
            "hola"
                | "hola mundo"
                | "hola a todos"
                | "buenos días"
                | "buenas noches"
                | "gracias"
                | "muchas gracias"
                | "por favor"
                | "hasta luego"
                | "nos vemos"
                | "cómo estás"
        ),
        _ => false,
    }
}

#[derive(Default)]
struct Table {
    words: HashMap<&'static str, &'static str>,
    longest: HashMap<char, usize>,
}

impl Table {
    fn load(&mut self, data: &'static str) {
        for line in data.lines().filter(|line| !line.starts_with('#')) {
            let Some((word, values)) = line.split_once('\t') else {
                continue;
            };
            let Some(first) = word.chars().next() else {
                continue;
            };
            let Some(best) = values.split_whitespace().next() else {
                continue;
            };
            self.words.insert(word, best);
            let max = self.longest.entry(first).or_default();
            *max = (*max).max(word.len());
        }
    }

    fn convert(&self, mut text: &str) -> String {
        let mut result = String::with_capacity(text.len());
        while let Some(first) = text.chars().next() {
            // Longest phrase wins, so 头发 becomes 頭髮 instead of 頭發.
            let max = self.longest.get(&first).copied().unwrap_or(0);
            let mut size = text.floor_char_boundary(max.min(text.len()));
            while size > 0 {
                if let Some(value) = self.words.get(&text[..size]) {
                    result.push_str(value);
                    break;
                }
                size = text.floor_char_boundary(size - 1);
            }
            if size == 0 {
                result.push(first);
                size = first.len_utf8();
            }
            text = &text[size..];
        }
        result
    }
}

#[derive(Default)]
struct Dictionaries {
    standard: Table,
    terms: Table,
    variants: Table,
}

// Keep the large phrase tables cold until conversion is actually necessary.
const CHARACTERS: &str = include_str!("../OpenCC/STCharacters.txt");
static SIMPLIFIED: LazyLock<HashSet<char>> = LazyLock::new(|| {
    CHARACTERS
        .lines()
        .filter(|line| !line.starts_with('#'))
        .filter_map(|line| line.split_once('\t'))
        .filter(|(word, values)| !values.split_whitespace().any(|v| v == *word))
        .filter_map(|(word, _)| word.chars().next())
        .collect()
});

static OPENCC: LazyLock<Dictionaries> = LazyLock::new(|| {
    let mut d = Dictionaries::default();
    d.standard.load(CHARACTERS);
    d.standard.load(include_str!("../OpenCC/STPhrases.txt"));
    d.terms.load(include_str!("../OpenCC/TWPhrases.txt"));
    d.variants.load(include_str!("../OpenCC/TWVariants.txt"));
    d
});

fn append_taiwan(output: &mut String, text: &str) {
    let mut copied = 0;
    let mut start = 0;
    let mut simplified = false;
    for (end, ch) in text
        .char_indices()
        .chain(std::iter::once((text.len(), '\0')))
    {
        if han(ch) {
            simplified |= SIMPLIFIED.contains(&ch);
            continue;
        }
        // Shared forms such as 台, 后 and 里 alone do not imply simplified text.
        if simplified {
            output.push_str(&text[copied..start]);
            let traditional = OPENCC.standard.convert(&text[start..end]);
            let local = OPENCC.terms.convert(&traditional);
            output.push_str(&OPENCC.variants.convert(&local));
            copied = end;
            simplified = false;
        }
        start = end + ch.len_utf8();
    }
    output.push_str(&text[copied..]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use Language::*;

    fn no_model(text: &str) -> String {
        run(text, &|| false, |part| {
            panic!("unnecessary model call for {part:?} in {text:?}")
        })
        .unwrap()
    }

    #[test]
    fn repair_truncated_identifier_only() {
        assert_eq!(
            preserve_integer("Platform 717?", "7號月台？".into()),
            "717號月台？"
        );
        assert_eq!(preserve_integer("Room 719?", "7號房？".into()), "719號房？");
        for (source, target) in [
            ("10,717 people", "7 人"),
            ("A 717 and 8", "7 和 8"),
            ("1000 points", "1 千分"),
            ("1717", "1,717"),
            ("1000", "0"),
            ("717", "七一七"),
        ] {
            assert_eq!(preserve_integer(source, target.to_owned()), target);
        }
    }

    #[test]
    fn local_only_preserves_protected_parts_in_all_languages() {
        let decorated = "  @Kai #chat\r\nhttps://example.com/游戏  `hello 软件`\n🐱 42";
        for lang in [TraditionalChinese, Japanese, English, Spanish, Korean] {
            assert_eq!(local_only(decorated, lang).as_deref(), Some(decorated));
        }
        assert_eq!(
            local_only("游戏 @软件\n头发、台后里乾", TraditionalChinese).as_deref(),
            Some("遊戲 @软件\n頭髮、台后里乾")
        );
    }

    #[test]
    fn local_only_matches_target_script_conservatively() {
        for (lang, text) in [
            (Japanese, "明日一緒に遊びませんか？"),
            (Japanese, "ﾐﾝﾅ､ｹﾞｰﾑｼﾖｳ!"),
            (Korean, "오늘 같이 게임할래요?\r\nㅋㅋㅋ"),
            (English, "Thank you!"),
            (Spanish, "¡BUENOS DÍAS!"),
        ] {
            assert_eq!(local_only(text, lang).as_deref(), Some(text));
        }
        for (lang, text) in [
            (Japanese, "明天晚上"),
            (Japanese, "こんにちは hi"),
            (Japanese, "ありがとう 안녕"),
            (Korean, "안녕하세요 日本語"),
            (TraditionalChinese, "謝謝 ありがとう"),
            (English, "¿Cómo estás?"),
            (English, "Merci beaucoup"),
            (English, "Hello gracias"),
            (Spanish, "What time are you free?"),
            (Spanish, "Hola everyone"),
            (Spanish, "Bonjour"),
        ] {
            assert!(local_only(text, lang).is_none(), "{lang:?}: {text}");
        }
    }

    #[test]
    fn translate_just_foreign_lines_without_chinese_postprocessing() {
        let input = "こんにちは！\n<@123> Hello there!\r\n`软件`";
        assert_eq!(local_only(input, Japanese), None);
        let result = run_to(input, Japanese, &|| false, |text, _| {
            assert_eq!(text, "Hello there!");
            Ok("やあ！".into())
        });
        assert_eq!(result.unwrap(), "こんにちは！\n<@123> やあ！\r\n`软件`");
        for lang in [Japanese, English, Spanish, Korean] {
            assert_eq!(
                run_to("测试", lang, &|| false, |_, _| Ok("软件".into())).unwrap(),
                "软件"
            );
        }
    }

    #[test]
    fn spanish_both_ways() {
        let input = "¡Hola! ¿Jugamos mañana en el café?";
        let chinese = "你好！明天在咖啡廳玩嗎？";
        let answer = run(input, &|| false, |s| {
            assert_eq!(s, input);
            Ok(chinese.to_owned())
        })
        .unwrap();
        assert_eq!(answer, chinese);
        let back = run_to(&answer, Language::Spanish, &|| false, |s, _| {
            assert_eq!(s, chinese);
            Ok(input.to_owned())
        })
        .unwrap();
        assert_eq!(back, input);
    }
    #[test]
    fn local_conversion() {
        assert_eq!(no_model("头发、软件、鼠标和游戏"), "頭髮、軟體、滑鼠和遊戲");
        assert_eq!(
            no_model("台后里乾，原來如此！ㄅㄆㄇ"),
            "台后里乾，原來如此！ㄅㄆㄇ"
        );
        assert_eq!(no_model("  1234 🐱\t\r\n  "), "  1234 🐱\t\r\n  ");
        assert_eq!(no_model(""), "");
    }

    #[test]
    fn preserve_discord_syntax() {
        let sample = "HTTP://example.com/软件?tag=old @玩家 #chat <@!123> <#45> <:name:34> :hi:\
            \r\n`abc软件` ` ` name@example.net discord.gg/ABC\
            \n```rs\nlet text = \"测试\";\n```\r\n```unclosed";
        assert_eq!(no_model(sample), sample);
    }

    #[test]
    fn translate_only_prose() {
        let text = "  Hello 世界!  @Kai\r\nありがとう。  https://example.com\r네\n";
        let out = run(text, &|| false, |part| match part {
            "Hello 世界!" => Ok(" 你好\r\n世界！ ".to_owned()),
            "ありがとう。" => Ok("谢谢。".to_owned()),
            "네" => Ok("是".to_owned()),
            _ => panic!("unexpected input"),
        })
        .unwrap();
        assert_eq!(
            out,
            "  你好 世界！  @Kai\r\n謝謝。  https://example.com\r是\n"
        );
    }

    #[test]
    fn chunking_preserves_characters_and_spaces() {
        let input = "x".repeat(699) + "🎵" + &"かな hello  🤖　".repeat(1200);
        let out = run(&input, &|| false, |part| {
            assert!(part.encode_utf16().count() <= 700);
            Ok(part.to_owned())
        })
        .unwrap();
        assert_eq!(out, input);
    }

    #[test]
    fn cancellation_and_failure_never_return_partial_text() {
        let stop = Cell::new(false);
        let res = run("hello\nworld", &|| stop.get(), |_| {
            stop.set(true);
            Ok("好".to_owned())
        });
        assert!(res.is_err());
        assert!(run("", &|| true, |_| unreachable!()).is_err());
        assert_eq!(
            run("abc", &|| false, |_| Err("timeout".into())),
            Err("timeout".into())
        );
    }

    #[test]
    fn kanji_notices_and_chinese_prose() {
        for (input, expected) in [
            ("立入禁止", "禁止進入"),
            ("🚫「立入禁止」！", "🚫「禁止進入」！"),
            ("你好 立入禁止", "你好 禁止進入"),
            ("本日休業 / 立入禁止", "今日公休 / 禁止進入"),
            ("本日 午後８時集合", "今天下午 8 點集合"),
            ("金曜日午後7時集合", "星期五下午 7 點集合"),
            (
                "@Kai 参加者募集中！\r\n软件更新完成",
                "@Kai 正在招募參加者！\r\n軟體更新完成",
            ),
            (
                "請準時到場。関係者以外立入禁止！",
                "請準時到場。非相關人員禁止進入！",
            ),
            (
                "https://example.com！立入禁止",
                "https://example.com！禁止進入",
            ),
        ] {
            assert_eq!(no_model(input), expected);
            assert_eq!(
                local_only(input, TraditionalChinese).as_deref(),
                Some(expected)
            );
        }
        for chinese in [
            "明日",
            "大丈夫",
            "東京",
            "你準備完了嗎？",
            "準備完了沒？",
            "更新完了再開機",
            "作業完了沒",
            "遊戲更新完成",
            "我去過東京駅",
            "請勿靠近「立入禁止」的區域。",
        ] {
            assert_eq!(no_model(chinese), chinese);
        }
        assert_eq!(
            local_only("立入禁止", Japanese).as_deref(),
            Some("立入禁止")
        );
        assert_eq!(local_only("東京駅東口集合", TraditionalChinese), None);
        let result = run_to(
            "東京駅東口集合",
            TraditionalChinese,
            &|| false,
            |input, lang| {
                assert_eq!(lang, Source::Kanji);
                assert!(lang.instruction(input, TraditionalChinese).contains("日文"));
                Ok("在東京站東口集合".into())
            },
        );
        assert_eq!(result.unwrap(), "在東京站東口集合");
    }

    #[test]
    fn mixed_sentences_keep_target_text_and_protected_spans() {
        let input =
            "明天一起吃飯嗎？ Can you book a table? ¿Cuántas personas vienen? 저는 두 명이에요.";
        let out = run_to(input, TraditionalChinese, &|| false, |part, lang| {
            Ok(match (part, lang) {
                ("Can you book a table?", Source::English) => "可以幫忙訂位嗎？",
                ("¿Cuántas personas vienen?", Source::Spanish) => "有幾個人會來？",
                _ => panic!("unexpected fragment {part} {lang:?}"),
            }
            .into())
        })
        .unwrap();
        assert_eq!(
            out,
            "明天一起吃飯嗎？ 可以幫忙訂位嗎？ 有幾個人會來？ 我這邊有兩人。"
        );
        assert_eq!(no_model("우리 팀은 12명입니다!"), "我們隊上有12人!");
        assert_eq!(
            no_model("우리 세 명이에요. ¡Hasta mañana!"),
            "我們有三人。 明天見!"
        );
        assert_eq!(
            local_only("저는 두 명이에요", Korean).as_deref(),
            Some("저는 두 명이에요")
        );
        let jp = run_to(
            "請準時到場。明日もよろしく！",
            Japanese,
            &|| false,
            |s, _| {
                assert_eq!(s, "請準時到場。");
                Ok("時間通りに来てください。".into())
            },
        )
        .unwrap();
        assert_eq!(jp, "時間通りに来てください。明日もよろしく！");
        let syntax =
            "<@123> 立入禁止 / `本日休業`  https://example.com/立入禁止\r\n#立入禁止 <:hi:234>";
        assert_eq!(no_model(syntax), syntax.replacen("立入禁止", "禁止進入", 1));
    }

    #[test]
    fn inline_language_switches_keep_names_numbers_and_same_language_context() {
        let mixed = "大家好 こんにちは 안녕하세요 Hello gracias";
        let out = run(mixed, &|| false, |s| {
            Ok(match s {
                "こんにちは" => "你好",
                "안녕하세요" => "您好",
                "Hello" => "哈囉",
                "gracias" => "謝謝",
                _ => panic!("unexpected fragment {s}"),
            }
            .into())
        })
        .unwrap();
        assert_eq!(out, "大家好 你好 您好 哈囉 謝謝");
        for text in [
            "Hello José!",
            "See you at the café.",
            "Dr. Lee paid $3.50. See you at 8:30.",
            "RTX 5060 Ti を使います。",
            "Meet on 01/02/2027 at 8:30!",
            "¡Hola! ¿Jugamos mañana en el café?",
        ] {
            let calls = Cell::new(0);
            run(text, &|| false, |part| {
                calls.set(calls.get() + 1);
                assert_eq!(part, text);
                Ok("測試".into())
            })
            .unwrap();
            assert_eq!(calls.get(), 1);
        }
    }

    #[test]
    fn cancelling_between_languages_returns_no_partial_message() {
        let stop = Cell::new(false);
        let calls = Cell::new(0);
        let answer = run(
            "你好！Hello! ¿Cómo estás? ありがとう。",
            &|| stop.get(),
            |_| {
                calls.set(calls.get() + 1);
                stop.set(true);
                Ok("你好".into())
            },
        );
        assert!(answer.is_err());
        assert_eq!(calls.get(), 1);
    }
}
