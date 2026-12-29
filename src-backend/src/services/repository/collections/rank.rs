//! 手动次序用的文字：按字节比就是先后，任何两个之间总能再插一个，所以挪一件只写一行。
//!
//! 每个是一串 62 进制的小数，不以 `0` 结尾：`0.V` 在 `0.Vk` 前面，两者之间还有 `0.VF`。

const DIGITS: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
const BASE: u64 = DIGITS.len() as u64;
/// 一整批排开、往最后面加时先用这么多位；往后加一千四百万件都不会变长。
const PLACES: usize = 4;
/// 一个最多写这么长。往同一条缝里插得太多、超过了就整批重新隔开。
const LONGEST: usize = 24;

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

/// 接在 `last` 后面的 `count` 个，空的是一件也没有。一个接一个，不对半分，免得越来越长。
pub(super) fn after(last: Option<&str>, count: usize) -> Vec<String> {
    let Some(last) = last else {
        return spread(count);
    };
    let ranks = std::iter::successors(Some(following(last)), |rank| Some(following(rank)));
    ranks.take(count).collect()
}

/// 排在 `first` 前面的 `count` 个，和 [`after`] 对称。
fn ahead(first: &str, count: usize) -> Vec<String> {
    let ranks = std::iter::successors(Some(preceding(first)), |rank| Some(preceding(rank)));
    let mut ranks = ranks.take(count).collect::<Vec<_>>();
    ranks.reverse();
    ranks
}

/// 排在 `low` 后面、`high` 前面的 `count` 个，空的是没有那一头。两头已经挨着、反了，或者再插就太长时没有，
/// 要整批重排。
pub(super) fn between(low: Option<&str>, high: Option<&str>, count: usize) -> Option<Vec<String>> {
    let ranks = match (low, high) {
        (low, None) => after(low, count),
        (None, Some(high)) => ahead(high, count),
        (Some(low), Some(high)) if low >= high => return None,
        (Some(low), Some(high)) => {
            let mut ranks = Vec::with_capacity(count);
            fill(low, high, count, &mut ranks);
            ranks
        }
    };
    ranks
        .iter()
        .all(|rank| rank.len() <= LONGEST)
        .then_some(ranks)
}

/// 紧跟在 `rank` 后面的一个：前几位加一，都到头了再往后看几位。
fn following(rank: &str) -> String {
    let (head, number) = first_group(rank, |number| number + 1 < BASE.pow(PLACES as u32));
    head + &fraction(number + 1, PLACES)
}

/// 紧挨在 `rank` 前面的一个：前几位减一，减到头了往后加几位，从最大的开始减。
fn preceding(rank: &str) -> String {
    let (head, number) = first_group(rank, |number| number > 0);
    match number {
        1 => head + &"0".repeat(PLACES) + &fraction(BASE.pow(PLACES as u32) - 1, PLACES),
        _ => head + &fraction(number - 1, PLACES),
    }
}

/// 每 [`PLACES`] 位当一个整数，第一个还能走一步的，和它前面的那几位。
fn first_group(rank: &str, movable: impl Fn(u64) -> bool) -> (String, u64) {
    let mut digits = rank.bytes().chain(std::iter::repeat(b'0'));
    let mut head = String::new();
    loop {
        let group = digits.by_ref().take(PLACES).collect::<Vec<_>>();
        let number = group
            .iter()
            .fold(0, |number, byte| number * BASE + digit(*byte) as u64);
        if movable(number) {
            return (head, number);
        }
        head.extend(group.into_iter().map(char::from));
    }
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

        // 往前加两万件也一样，减到头了只多几位。
        let mut ranks = spread(3);
        for turn in 0..20_000 {
            let added = between(None, Some(&ranks[0]), 1 + turn % 3).expect("前面");
            ranks.splice(0..0, added);
        }
        assert_ordered(&ranks);
        assert!(ranks[0].len() <= PLACES);
        let first = preceding("0001");
        assert_eq!(first, "0000zzzz");
        assert_ordered(&[preceding(&first), first, "0001".to_string()]);

        // 反复往同一条缝里插，插到太长就要整批重排，不会一直变长。
        let mut ranks = spread(2);
        let mut turns = 0;
        while let Some(added) = between(Some(&ranks[0]), Some(&ranks[1]), 1 + turns % 3) {
            ranks.splice(1..1, added);
            assert_ordered(&ranks);
            turns += 1;
        }
        assert!((40..1_000).contains(&turns), "{turns}");
        assert!(ranks.iter().all(|rank| rank.len() <= LONGEST));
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
