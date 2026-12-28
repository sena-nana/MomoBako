//! 联网候选源比名字用的相似度。

use std::collections::HashMap;

/// 两段文字有多像，0 到 1：去掉大小写、空白和标点以后一样是 1，否则比相邻两个字的重合程度（Dice 系数）。
pub fn similarity(left: &str, right: &str) -> f64 {
    let (left, right) = (plain(left), plain(right));
    if left.is_empty() || right.is_empty() {
        return 0.0;
    }
    if left == right {
        return 1.0;
    }
    let mut pairs = HashMap::new();
    for pair in left.windows(2) {
        *pairs.entry(pair).or_insert(0_usize) += 1;
    }
    let shared = right
        .windows(2)
        .filter(|pair| match pairs.get_mut(*pair) {
            Some(count) if *count > 0 => {
                *count -= 1;
                true
            }
            _ => false,
        })
        .count();
    let total = left.len() + right.len() - 2;
    if total == 0 {
        0.0
    } else {
        2.0 * shared as f64 / total as f64
    }
}

fn plain(text: &str) -> Vec<char> {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn similarity_ignores_case_and_punctuation() {
        assert_eq!(similarity("Night-Flight!", "night flight"), 1.0);
        assert_eq!(similarity("夜", "昼"), 0.0);
        assert_eq!(similarity("", "昼"), 0.0);
        let close = similarity("夜航船", "夜航");
        assert!(close > 0.5 && close < 1.0, "{close}");
    }
}
