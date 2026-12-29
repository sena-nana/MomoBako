//! 手动次序用的文字：按字节比就是先后，任何两个之间总能再插一个，所以挪一件只写一行。
//!
//! 每个是一串 62 进制的小数，不以 `0` 结尾：`0.V` 在 `0.Vk` 前面，两者之间还有 `0.VF`。

const DIGITS: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
const BASE: u64 = DIGITS.len() as u64;
/// 一整批排开、往最后面加时先用这么多位；往后加一千四百万件都不会变长。
const PLACES: usize = 4;

fn digit(byte: u8) -> usize {
    DIGITS.iter().position(|known| *known == byte).unwrap_or(0)
}

/// 整数写成 `places` 位小数，末尾的 `0` 去掉。
fn fraction(mut number: u64, places: usize) -> String {
    let mut text = vec![b'0'; places];
    for place in text.iter_mut().rev() {
        *place = DIGITS[(number % BASE) as usize];
        number /= BASE;
    }
    let text = String::from_utf8_lossy(&text);
    text.trim_end_matches('0').to_string()
}

/// 一整批从头排，各隔一样远。
pub(super) fn spread(count: usize) -> Vec<String> {
    let mut places = PLACES;
    while BASE.pow(places as u32) <= 2 * count as u64 {
        places += 1;
    }
    let step = BASE.pow(places as u32) / (count as u64 + 1);
    (1..=count as u64)
        .map(|at| fraction(at * step, places))
        .collect()
}

/// 排在 `after` 后面、`before` 前面的 `count` 个，空的是没有那一头。两头已经挨着或者反了时没有，要整批重排。
pub(super) fn between(
    after: Option<&str>,
    before: Option<&str>,
    count: usize,
) -> Option<Vec<String>> {
    if let (Some(after), Some(before)) = (after, before) {
        if after >= before {
            return None;
        }
    }
    let mut ranks = Vec::with_capacity(count);
    match (after, before) {
        (None, None) => ranks = spread(count),
        // 往最后面加是最常见的，一个接一个，不对半分，免得越来越长。
        (Some(after), None) => {
            let mut last = after.to_string();
            for _ in 0..count {
                last = following(&last);
                ranks.push(last.clone());
            }
        }
        (after, Some(before)) => fill(after.unwrap_or(""), before, count, &mut ranks),
    }
    Some(ranks)
}

/// 紧跟在 `rank` 后面的一个：前几位加一。
fn following(rank: &str) -> String {
    let places = rank.len().max(PLACES);
    // 前几位都到头了就再往后加一位。
    (PLACES..=places + 1)
        .find_map(|places| {
            let digits = rank.bytes().chain(std::iter::repeat(b'0')).take(places);
            let head = digits.clone().take(places - PLACES);
            let head = head.map(char::from).collect::<String>();
            let tail = digits
                .skip(places - PLACES)
                .fold(0, |number, byte| number * BASE + digit(byte) as u64);
            let next = tail + 1;
            (next < BASE.pow(PLACES as u32)).then(|| head + &fraction(next, PLACES))
        })
        .unwrap_or_else(|| format!("{rank}V"))
}

/// 对半分着填，长度只跟个数的对数走。
fn fill(after: &str, before: &str, count: usize, ranks: &mut Vec<String>) {
    if count == 0 {
        return;
    }
    let middle = midpoint(after, Some(before));
    fill(after, &middle, count / 2, ranks);
    ranks.push(middle.clone());
    fill(&middle, before, count - count / 2 - 1, ranks);
}

/// 两个小数中间的一个。`after` 要比 `before` 小，空的 `after` 是 0，空的 `before` 是 1。
fn midpoint(after: &str, before: Option<&str>) -> String {
    if let Some(before) = before {
        let padded = after.bytes().chain(std::iter::repeat(b'0'));
        let same = padded.zip(before.bytes()).take_while(|(a, b)| a == b);
        let same = same.count();
        if same > 0 {
            let rest = after.get(same..).unwrap_or("");
            return before[..same].to_string() + &midpoint(rest, Some(&before[same..]));
        }
    }
    let low = after.bytes().next().map_or(0, digit);
    let high = before.map_or(DIGITS.len(), |before| {
        before.bytes().next().map_or(DIGITS.len(), digit)
    });
    if high - low > 1 {
        return char::from(DIGITS[(low + high) / 2]).to_string();
    }
    match before {
        // 只差一位而 `before` 后面还有：只取它的第一位就在中间。
        Some(before) if before.len() > 1 => before[..1].to_string(),
        _ => char::from(DIGITS[low]).to_string() + &midpoint(after.get(1..).unwrap_or(""), None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_ordered(ranks: &[String]) {
        for pair in ranks.windows(2) {
            assert!(pair[0] < pair[1], "{} 应该在 {} 前面", pair[0], pair[1]);
        }
        assert!(ranks
            .iter()
            .all(|rank| !rank.is_empty() && !rank.ends_with('0')));
    }

    /// 一整批、往后加、往前加、往中间插，次序都对。
    #[test]
    fn there_is_always_room() {
        for count in [0, 1, 2, 61, 62, 63, 5_000] {
            let ranks = spread(count);
            assert_eq!(ranks.len(), count);
            assert_ordered(&ranks);
        }
        let mut ranks = between(None, None, 3).expect("空的");
        // 往后加两万件还是短的。
        for _ in 0..20_000 {
            ranks.extend(between(ranks.last().map(String::as_str), None, 1).expect("后面"));
        }
        assert_ordered(&ranks);
        assert!(ranks.last().is_some_and(|rank| rank.len() <= PLACES));

        // 反复往同一个缝里插、往最前面插。
        let mut ranks = spread(2);
        for turn in 0..300 {
            let at = turn % 2;
            let after = (at > 0).then(|| ranks[at - 1].as_str());
            let added = between(after, Some(&ranks[at]), 1 + turn % 3).expect("中间");
            ranks.splice(at..at, added);
            assert_ordered(&ranks);
        }
    }

    /// 前几位都到头了也接得下去。
    #[test]
    fn the_last_rank_can_be_followed() {
        for rank in ["zzzz", "zzzzz", "zzzzzzzzz", "V", "zzzy"] {
            let next = between(Some(rank), None, 3).expect("后面");
            assert!(next[0].as_str() > rank, "{rank} → {}", next[0]);
            assert_ordered(&next);
        }
    }

    /// 两头一样或者反了没法插，要整批重排。
    #[test]
    fn touching_ranks_have_no_room() {
        assert_eq!(between(Some("V"), Some("V"), 1), None);
        assert_eq!(between(Some("W"), Some("V"), 1), None);
        let tight = between(Some("V"), Some("V01"), 5).expect("很窄也行");
        assert_ordered(&tight);
        assert!(tight[0].as_str() > "V" && tight[4].as_str() < "V01");
    }
}
