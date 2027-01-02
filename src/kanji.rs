//! Japanese notices and chat fragments that contain no kana. Many short
//! strings (東京, 明日, 大丈夫) are also valid Chinese. Prefer leaving those alone.
use regex::Regex;
use std::sync::LazyLock;

/// Translate whole, unambiguous phrases only. A partial match should never
/// replace text inside a longer sentence or an identifier.
pub(crate) fn translation(text: &str) -> Option<&'static str> {
    Some(match text {
        "立入禁止" => "禁止進入",
        "立入厳禁" => "嚴禁進入",
        "関係者以外立入禁止" => "非相關人員禁止進入",
        "無断転載禁止" => "未經許可，禁止轉載",
        "撮影禁止" => "禁止拍攝",
        "駐車禁止" => "禁止停車",
        "通行止" | "通行禁止" => "禁止通行",
        "全面通行止" => "全面禁止通行",
        "車両通行止" | "車両通行禁止" => "禁止車輛通行",
        "車両進入禁止" => "禁止車輛進入",
        "歩行者通行止" => "禁止行人通行",
        "工事中" => "施工中",
        "本当" => "真的",
        "誕生日" => "生日",
        "月曜日" => "星期一",
        "火曜日" => "星期二",
        "水曜日" => "星期三",
        "木曜日" => "星期四",
        "金曜日" => "星期五",
        "土曜日" => "星期六",
        "日曜日" => "星期日",
        "本日休業" => "今日公休",
        "本日定休" => "今天是公休日",
        "本日営業終了" => "今日營業已結束",
        "営業中" => "營業中",
        "発売開始" => "開始販售",
        "販売中" => "販售中",
        "予約受付中" => "開放預約中",
        "参加者募集" => "招募參加者",
        "参加者募集中" => "正在招募參加者",
        "参加希望" => "我想參加",
        "参加可能" => "可以參加",
        "初心者歓迎" => "歡迎新手",
        "初心者大歓迎" => "非常歡迎新手",
        "招待希望" => "請邀請我",
        "対戦相手募集中" => "正在尋找對戰對手",
        "準備完了" => "準備就緒",
        "戦闘開始" => "戰鬥開始",
        "接続中" => "連線中",
        "接続失敗" => "連線失敗",
        "一時離席" | "離席中" => "暫時離開",
        "休憩中" => "休息中",
        "募集終了" => "招募已結束",
        "受付終了" => "已停止受理",
        "満員御礼" => "名額已滿，感謝支持",
        _ => return None,
    })
}

// Anchored to a whole notice. Preserve the clock convention and avoid
// confusing a scheduled stream with a generic transmission.
static SCHEDULE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"^(本日|今日|明日|[月火水木金土日]曜日)?[ 　]*(午前|午後)?[ 　]*([0-9０-９]{1,2})時[ 　]*",
        r"(?:(半)|([0-9０-９]{1,2})分)?[ 　]*",
        r"(配信開始|配信終了|集合|開始|終了|開演|開場)(予定)?$",
    ))
    .unwrap()
});

pub(crate) fn schedule(text: &str) -> Option<String> {
    if !text.contains('時') {
        return None;
    }
    let parts = SCHEDULE.captures(text)?;
    let day = match parts.get(1).map(|m| m.as_str()) {
        Some("明日") => "明天",
        Some(day) if day.ends_with("曜日") => translation(day)?,
        Some(_) => "今天",
        None => "",
    };
    let period = match parts.get(2).map(|m| m.as_str()) {
        Some("午前") => "上午",
        Some(_) => "下午",
        None => "",
    };
    let number = |s: &str| {
        s.chars().fold(0, |n, ch| {
            let zero = if ch.is_ascii() { '0' } else { '０' };
            n * 10 + (ch as u32 - zero as u32)
        })
    };
    let hour = number(&parts[3]);
    let minute = parts.get(5).map(|m| number(m.as_str()));
    if hour > 23 || (!period.is_empty() && hour > 12) || minute.is_some_and(|n| n > 59) {
        return None;
    }
    let planned = if parts.get(7).is_some() { "預計" } else { "" };
    let action = match &parts[6] {
        "配信開始" => "開始直播",
        "配信終了" => "結束直播",
        "開演" => "開演",
        "開場" => "開放入場",
        other => other,
    };
    let mut out = format!("{planned}{day}{period}");
    if !out.is_empty() {
        out.push(' ');
    }
    out.push_str(&format!("{hour} 點"));
    if parts.get(4).is_some() {
        out.push('半');
    } else if let Some(n) = minute {
        out.push_str(&format!(" {n} 分"));
    }
    out.push_str(action);
    Some(out)
}

// Match productive Japanese compounds, not a single shared word such as
// 参加 (also Simplified Chinese), 募集 or 明日 on their own.
static COMPOUND: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"立入(?:禁止|制限)|(?:撮影|駐車|無断転載|持込)禁止|工事中|通行止",
        r"|(?:本日|終日|臨時)(?:休業|定休|休館|休園|運休|貸切)",
        r"|[月火水木金土日]曜日|誕生日|(?:本日|明日|次回)(?:午前|午後|予定|定休日)",
        r"|(?:予約|参加|応募|注文)受付|受付(?:中|開始|終了|時間|場所)",
        r"|(?:参加者|仲間|協力者|同行者|入隊者|初心者)募集|参加費無料",
        r"|(?:参加|招待|同行|入隊|入室)(?:希望|予定|可能|不可)(?:$|[\s\p{P}])",
        r"|新規(?:参加|加入|募集|登録|作成)|攻略情報(?:募集|掲示板|一覧)",
        r"|(?:準備|設定|購入|注文|入金|作業|更新|通信)完了(?:$|[\s\p{P}])",
        r"|(?:離席|休憩|配信|調整作業)中|一時離席|満員御礼",
        r"|(?:募集|配信|試合|作業|入場)終了|配信開始",
        r"|(?:開催|配信|開始|終了|集合)予定",
        r"|(?:午前|午後)[0-9０-９一二三四五六七八九十]+時(?:半|集合|開始|開催|予定)",
        r"|[0-9０-９]+(?:円|名募集|時集合|時開演|時開場)",
    ))
    .unwrap()
});

/// A positive result routes this fragment to Japanese translation. Shared
/// simplified forms (国, 会, 学, 体, 参, 当, 来, 台) are deliberately not cues.
pub(crate) fn likely_japanese(text: &str) -> bool {
    if translation(text).is_some() || (text.contains('時') && SCHEDULE.is_match(text)) {
        return true;
    }
    let mut distinct = false;
    let mut letters = 0;
    for ch in text.chars().filter(|ch| ch.is_alphabetic()) {
        // Chinese sentences often quote Japanese names and signs.
        if "我你妳您們们嗎吗呢吧啊啦這这說说让谁请已".contains(ch) {
            return false;
        }
        letters += 1;
        distinct |= "駅売図関気実変乗読録続済転戦闘応様歓広発楽辺沢帰処検単観専経験鉄薬働営渋塩県覚焼掲拡対険択団収総価込払労雑権証継両".contains(ch);
    }
    if letters == 0 || !(distinct && letters >= 2 || COMPOUND.is_match(text)) {
        return false;
    }
    ![
        "請問",
        "請勿",
        "請先",
        "」的",
        "』的",
        "”的",
        "中文",
        "日文",
        "今天",
        "明天",
        "都準備",
        "的準備",
        "在哪裡",
    ]
    .iter()
    .any(|cue| text.contains(cue))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_phrases_are_whole_matches_only() {
        for (source, target) in [
            ("立入禁止", "禁止進入"),
            ("関係者以外立入禁止", "非相關人員禁止進入"),
            ("本日休業", "今日公休"),
            ("本日営業終了", "今日營業已結束"),
            ("工事中", "施工中"),
            ("車両通行止", "禁止車輛通行"),
            ("歩行者通行止", "禁止行人通行"),
            ("発売開始", "開始販售"),
            ("販売中", "販售中"),
            ("参加者募集中", "正在招募參加者"),
            ("準備完了", "準備就緒"),
        ] {
            assert_eq!(translation(source), Some(target));
            assert!(likely_japanese(source));
        }
        assert_eq!(translation("本日休業！"), None);
        assert_eq!(translation("已經準備完了嗎"), None);
    }

    #[test]
    fn notices_preserve_the_time_and_action() {
        for (source, target) in [
            ("本日20時配信開始", "今天 20 點開始直播"),
            ("8時開始予定", "預計 8 點開始"),
            ("明日午前9時30分集合", "明天上午 9 點 30 分集合"),
            ("本日 午後８時半 配信終了", "今天下午 8 點半結束直播"),
            (
                "明日２１時１５分配信開始予定",
                "預計明天 21 點 15 分開始直播",
            ),
            ("22時開演", "22 點開演"),
            ("金曜日午後7時集合", "星期五下午 7 點集合"),
        ] {
            assert!(likely_japanese(source), "{source}");
            assert_eq!(schedule(source).as_deref(), Some(target));
        }
        for invalid in [
            "明天上午8時集合",
            "今天20時開始直播",
            "我8時集合",
            "8時開始予定？",
            "25時配信開始",
            "21時75分集合",
            "午後20時開始",
            "本日20時配信開始後",
        ] {
            assert_eq!(schedule(invalid), None, "{invalid}");
        }
    }

    #[test]
    fn numeric_notices_and_unseen_compounds_are_recognized() {
        for source in [
            "東京駅東口",
            "秋季大会参加者募集",
            "【同行希望】２名",
            "全員準備完了！",
            "残席３名募集",
            "本日 午後８時集合",
            "22時開演",
            "500円",
            "登録受付時間変更",
            "期間限定無料配信中",
            "大型更新作業完了",
            "無断撮影禁止",
            "運転見合",
            "８時開始予定",
            "本日20時配信開始",
            "新規参加者",
            "対戦相手待機中",
            "戦闘準備中",
            "攻略情報募集",
            "新規登録",
        ] {
            assert!(likely_japanese(source), "{source}");
        }
    }

    #[test]
    fn shared_forms_and_chinese_sentences_are_not_japanese() {
        for source in [
            "",
            "123！",
            "大丈夫",
            "東京",
            "明日",
            "今日休息",
            "全員集合",
            "本日限定",
            "参加会议",
            "参加人员名单",
            "今天晚上八点参加比赛",
            "国家发展",
            "学习软件",
            "我都準備完了",
            "你準備完了嗎？",
            "請問新宿駅在哪裡",
            "這是日文的立入禁止",
            "明天晚上 8 點一起玩",
            "遊戲更新完成",
            "募集隊友",
            "新手招募中",
            "遊戲已經準備完了",
            "準備完了就出發",
            "他都準備完了",
            "今天參加活動",
            "攻略情報",
            "新規定",
            "參加聚會",
            "有人参加希望工程吗",
            "志愿参加希望工程",
        ] {
            assert!(!likely_japanese(source), "{source}");
            assert_eq!(translation(source), None);
        }
    }
}
