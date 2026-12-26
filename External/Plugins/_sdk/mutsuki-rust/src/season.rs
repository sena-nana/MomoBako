//! 作品名里的季：从末尾拆出是第几季，和季的统一写法。文件名解析器和联网候选源共用。

/// 从标题末尾拆出季：「第二季」「第2期」「Season 2」「2nd Season」「S2」。
pub fn split_season(title: &str) -> (&str, Option<u32>) {
    let title = title.trim();
    if let Some(at) = title.rfind('第') {
        let rest = &title[at + '第'.len_utf8()..];
        if let Some(number) = rest.strip_suffix(['季', '期']) {
            if let Some(number) = season_number(number.trim()) {
                return (trim(&title[..at]), Some(number));
            }
        }
    }
    let lower = title.to_ascii_lowercase();
    if let Some(at) = lower.rfind("season") {
        let (before, after) = (lower[..at].trim_end(), lower[at + 6..].trim());
        if after.is_empty() {
            // 「2nd Season」
            let word = before.rsplit(' ').next().unwrap_or_default();
            let digits = word.trim_end_matches(|c: char| c.is_ascii_alphabetic());
            if digits.len() < word.len() {
                if let Some(number) = season_number(digits) {
                    return (trim(&title[..before.len() - word.len()]), Some(number));
                }
            }
        } else if let Some(number) = season_number(after) {
            return (trim(&title[..at]), Some(number));
        }
    }
    let word = title.rsplit(' ').next().unwrap_or_default();
    if let Some(number) = word.strip_prefix(['S', 's']).and_then(season_number) {
        return (trim(&title[..title.len() - word.len()]), Some(number));
    }
    (title, None)
}

/// 一到三十的季号，阿拉伯数字或中文数字。
fn season_number(text: &str) -> Option<u32> {
    let digits = text.len() <= 2 && text.bytes().all(|byte| byte.is_ascii_digit());
    let number = if digits {
        text.parse().ok()?
    } else {
        chinese_number(text)?
    };
    (1..=30).contains(&number).then_some(number)
}

/// 一到九十九的中文数字：「八」「十二」「二十」「二十三」。
pub fn chinese_number(text: &str) -> Option<u32> {
    let one = |text: &str| {
        let mut letters = text.chars();
        let letter = letters.next().filter(|_| letters.next().is_none())?;
        let at = "一二三四五六七八九"
            .chars()
            .position(|digit| digit == letter)?;
        Some(at as u32 + 1)
    };
    let Some((tens, low)) = text.split_once('十') else {
        return one(text);
    };
    let tens = if tens.is_empty() { 1 } else { one(tens)? };
    let low = if low.is_empty() { 0 } else { one(low)? };
    Some(tens * 10 + low)
}

/// 季的统一写法，十以内用中文数字，这样「S2」和「第二季」是同一季。
pub fn season_title(number: u32) -> String {
    let digits: Vec<char> = "一二三四五六七八九十".chars().collect();
    match digits.get(number.wrapping_sub(1) as usize) {
        Some(digit) => format!("第{digit}季"),
        None => format!("第 {number} 季"),
    }
}

/// 去掉两头的空白和连接符。
pub fn trim(text: &str) -> &str {
    text.trim_matches(|c: char| c.is_whitespace() || "-–—_~～.★".contains(c))
}
