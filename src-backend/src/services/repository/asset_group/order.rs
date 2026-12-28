//! 组内次序：数字按大小比，文字按自然序比。

use std::cmp::Ordering;

use super::text_of;
use serde::{Deserialize, Serialize};

/// 组内排序用的值。数字和 `3/12` 这样的序号按数字比，排在文字前面；文字按自然序比。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub(super) enum OrderValue {
    Number(f64),
    Text(String),
}

impl OrderValue {
    pub(super) fn read(value: &serde_json::Value) -> Option<Self> {
        let text = text_of(value)?;
        Some(match serial_number(&text) {
            Some(number) => Self::Number(number),
            None => Self::Text(text.to_lowercase()),
        })
    }

    fn compare(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Number(left), Self::Number(right)) => left.total_cmp(right),
            (Self::Number(_), Self::Text(_)) => Ordering::Less,
            (Self::Text(_), Self::Number(_)) => Ordering::Greater,
            (Self::Text(left), Self::Text(right)) => natural_cmp(left, right),
        }
    }
}

/// 数字，或者 `3/12` 这样的「第几个 / 总数」。`1/序章.mp3` 是路径，不算序号。
fn serial_number(text: &str) -> Option<f64> {
    let number = |part: &str| {
        part.trim()
            .parse::<f64>()
            .ok()
            .filter(|number| number.is_finite())
    };
    match text.split_once('/') {
        Some((position, total)) => number(total).and(number(position)),
        None => number(text),
    }
}

/// 自然序：连着的数字按大小比，`2.mp3` 排在 `10.mp3` 前面；其余按字符比。
pub(in super::super) fn natural_cmp(left: &str, right: &str) -> Ordering {
    let (mut left_rest, mut right_rest) = (left, right);
    while !left_rest.is_empty() && !right_rest.is_empty() {
        let (left_part, left_next) = split_segment(left_rest);
        let (right_part, right_next) = split_segment(right_rest);
        let digits = |part: &str| part.starts_with(|character: char| character.is_ascii_digit());
        let order = if digits(left_part) && digits(right_part) {
            // 去掉前导零以后，位数多的大，一样多的按字符比，多长的数字都不会溢出。
            let left_part = left_part.trim_start_matches('0');
            let right_part = right_part.trim_start_matches('0');
            left_part
                .len()
                .cmp(&right_part.len())
                .then_with(|| left_part.cmp(right_part))
        } else {
            left_part.cmp(right_part)
        };
        if order.is_ne() {
            return order;
        }
        (left_rest, right_rest) = (left_next, right_next);
    }
    left_rest
        .len()
        .cmp(&right_rest.len())
        .then_with(|| left.cmp(right))
}

/// 自然序的字节键：两个键按字节比，和 [`natural_cmp`] 比文字的先后一样，能存进索引直接排。
/// 只差在数字前导零上的两段文字键相同，由调用方再比原文。
///
/// 算法：文字的每个字节加二，数字段前面放一个比它们都小的 1，这样 `a1` 在 `a-` 前面；开头就是数字时放
/// `0` 该在的位置。数字去掉前导零，先写位数再写数字。
pub(in super::super) fn natural_key(text: &str) -> Vec<u8> {
    let mut key = Vec::with_capacity(text.len() + 8);
    let mut rest = text;
    while !rest.is_empty() {
        let (part, next) = split_segment(rest);
        if part.starts_with(|character: char| character.is_ascii_digit()) {
            let digits = part.trim_start_matches('0');
            key.push(if key.is_empty() { b'0' + 2 } else { 1 });
            match u8::try_from(digits.len()) {
                Ok(length) if length < u8::MAX => key.push(length),
                _ => {
                    key.push(u8::MAX);
                    key.extend((digits.len() as u64).to_be_bytes());
                }
            }
            key.extend(digits.bytes());
        } else {
            key.extend(part.bytes().map(|byte| byte + 2));
        }
        rest = next;
    }
    key
}

/// 开头连着的一段数字或一段非数字，和剩下的部分。
fn split_segment(text: &str) -> (&str, &str) {
    let digits = text.starts_with(|character: char| character.is_ascii_digit());
    let end = text
        .find(|character: char| character.is_ascii_digit() != digits)
        .unwrap_or(text.len());
    text.split_at(end)
}

/// 逐个字段比，没有值的排在后面。
pub(super) fn compare_order(left: &[Option<OrderValue>], right: &[Option<OrderValue>]) -> Ordering {
    left.iter()
        .zip(right)
        .map(|pair| match pair {
            (Some(left), Some(right)) => left.compare(right),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        })
        .find(|order| order.is_ne())
        .unwrap_or(Ordering::Equal)
}
