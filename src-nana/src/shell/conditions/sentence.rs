//! 智能文件夹的条件写成一句话：「收下 5 MB 以上 的 竖图，并且 标签有 人物 或 评分 4 星以上，但不要 标了 已用过 的」。
//!
//! 句子切成一段段，能点的词带着它在树里的位置。只收一种类型或一种形状时，它当名词放在最后。

use super::words::Words;
use super::{Path, children, fields};
use crate::backend::services::repository::Condition;

/// 句子里的一段。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Piece {
    /// 不能点的字。
    Text(String),
    /// 一条条件，点了就改它。
    Word { path: Path, label: String },
    /// 要看成一体的几条，画在同一块底上。
    Group(Vec<Piece>),
}

/// 当名词用的那一条：只选了一种类型，没有时是只选了一种形状。
pub(crate) fn noun(items: &[Condition]) -> Option<usize> {
    [fields::KIND, fields::SHAPE].iter().find_map(|field| {
        items.iter().position(|item| match item {
            Condition::Field(leaf) => {
                leaf.field == *field && leaf.op == "is" && fields::values(leaf).len() == 1
            }
            _ => false,
        })
    })
}

fn text(text: impl Into<String>) -> Piece {
    Piece::Text(text.into())
}

/// 整句，不带最后的「再加一条」和句号。
pub(crate) fn pieces(items: &[Condition], words: &Words<'_>) -> Vec<Piece> {
    if items.is_empty() {
        return vec![text("收下全部素材")];
    }
    let noun = noun(items);
    let word = |index: usize| Piece::Word {
        path: vec![index],
        label: words.full(&items[index]),
    };
    let mut plain = Vec::new();
    let mut groups = Vec::new();
    let mut unwanted = Vec::new();
    for (index, item) in items.iter().enumerate() {
        match item {
            _ if Some(index) == noun => {}
            Condition::Field(_) | Condition::Unread(_) => plain.push(word(index)),
            Condition::None(group) => unwanted.extend(
                (0..group.none.len()).map(|inner| nested(items, vec![index, inner], words, true)),
            ),
            Condition::All(_) | Condition::Any(_) => {
                groups.push(nested(items, vec![index], words, false));
            }
        }
    }
    let mut found = vec![text("收下")];
    let any_plain = !plain.is_empty();
    join(&mut found, plain, "、");
    if any_plain {
        found.push(text("的"));
    }
    found.push(noun.map_or_else(|| text("素材"), word));
    for group in groups {
        found.push(text("，并且"));
        found.push(group);
    }
    if !unwanted.is_empty() {
        found.push(text("，但不要"));
        join(&mut found, unwanted, "或");
        found.push(text("的"));
    }
    found
}

fn join(found: &mut Vec<Piece>, pieces: Vec<Piece>, with: &str) {
    for (index, piece) in pieces.into_iter().enumerate() {
        if index > 0 {
            found.push(text(with));
        }
        found.push(piece);
    }
}

/// 一个分组：里面的条件用「或」「并且」连，再往里的分组也一样。
fn nested(items: &[Condition], path: Path, words: &Words<'_>, unwanted: bool) -> Piece {
    let Some(found) = super::at(items, &path) else {
        return text("");
    };
    let Some(inner) = children(found) else {
        let label = if unwanted {
            words.unwanted(found)
        } else {
            words.full(found)
        };
        return Piece::Word { path, label };
    };
    let with = match found {
        Condition::All(_) => "并且",
        _ => "或",
    };
    let mut pieces = Vec::new();
    if matches!(found, Condition::None(_)) {
        pieces.push(text("不要"));
    }
    let inner = (0..inner.len())
        .map(|index| nested(items, [&path[..], &[index]].concat(), words, unwanted))
        .collect();
    join(&mut pieces, inner, with);
    Piece::Group(pieces)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 把句子接成一行，能点的词加方括号，分组加圆括号。
    fn flat(pieces: &[Piece]) -> String {
        pieces
            .iter()
            .map(|piece| match piece {
                Piece::Text(text) => text.clone(),
                Piece::Word { label, .. } => format!("[{label}]"),
                Piece::Group(inner) => format!("({})", flat(inner)),
            })
            .collect()
    }

    #[test]
    fn the_sentence_matches_the_board() {
        let words = Words { plugins: &[] };
        let mut items = vec![
            Condition::field("asset.sizeBytes", "gte", 5 * 1024 * 1024),
            Condition::field("media.shape", "is", "portrait"),
            Condition::any([
                Condition::field("tags", "is", "人物"),
                Condition::field("rating", "gte", 4),
            ]),
            Condition::none([Condition::field("tags", "is", "已用过")]),
        ];
        let pieces = pieces(&items, &words);
        assert_eq!(
            flat(&pieces),
            "收下[5 MB 以上]的[竖图]，并且([标签有 人物]或[评分 4 星以上])，但不要[标了 已用过]的"
        );
        let Piece::Group(group) = &pieces[5] else {
            panic!("第六段是分组：{pieces:?}");
        };
        assert!(matches!(&group[2], Piece::Word { path, .. } if *path == [2, 1]));

        items.truncate(1);
        assert_eq!(
            flat(&super::pieces(&items, &words)),
            "收下[5 MB 以上]的素材"
        );
        assert_eq!(flat(&super::pieces(&[], &words)), "收下全部素材");
        let deep = [Condition::any([
            Condition::all([
                Condition::field("tags", "is", "甲"),
                Condition::field("tags", "is", "乙"),
            ]),
            Condition::field("tags", "empty", serde_json::Value::Null),
        ])];
        assert_eq!(
            flat(&super::pieces(&deep, &words)),
            "收下素材，并且(([标签有 甲]并且[标签有 乙])或[一个标签都没标])"
        );
    }
}
