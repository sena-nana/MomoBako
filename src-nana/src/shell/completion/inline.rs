//! 视频页把查到的候选写在字段旁边：一条候选时用，每个字段后面跟着「换成这个」或「记下来」，点了只写这一个。
//! 会让文件离开现在这一组的分组字段默认写进整组，走批量编辑，能撤销。候选不止一条时分不清写的是哪一条，
//! 仍列成卡片（`completion/card_view.rs`）。

use super::card::{CandidateCard, Cards};
use super::sources::Source;
use super::{Form, wanted_id};
use crate::shell::ShellViewModel;
use crate::shell::field_labels::field_text;

/// 一个字段的候选值。
#[derive(Clone, Debug, PartialEq)]
pub(in crate::shell) struct FieldOffer {
    pub key: String,
    pub label: String,
    /// 文件上现在写的，空着时是空串。
    pub old: String,
    pub value: String,
    /// 现在能写；还不知道同组有哪些文件时先不能写。
    pub ready: bool,
}

/// 写在字段旁边的一条候选。
#[derive(Clone, Debug, PartialEq)]
pub(in crate::shell) struct FieldOffers {
    pub index: usize,
    /// 来源和编号：「Bangumi 412207」。
    pub source: String,
    pub cover_url: Option<String>,
    pub fields: Vec<FieldOffer>,
}

/// 只有一条候选、又在视频页或阅读页上时，它写在字段旁边。
pub(super) fn offers(
    model: &ShellViewModel,
    cards: &Cards,
    listed: &[CandidateCard],
    sources: &[Source],
) -> Option<FieldOffers> {
    let [card] = listed else {
        return None;
    };
    if crate::shell::media_page::medium(model).is_none() {
        return None;
    }
    let fills = card
        .fills
        .iter()
        .map(|row| (&row.key, &row.label, "", &row.value));
    let swaps = card
        .swaps
        .iter()
        .map(|row| (&row.key, &row.label, row.old.as_str(), &row.new));
    let fields = fills
        .chain(swaps)
        .map(|(key, label, old, value)| FieldOffer {
            ready: cards.writes_now(card.index, key),
            key: key.clone(),
            label: label.clone(),
            old: old.into(),
            value: value.clone(),
        })
        .collect();
    Some(FieldOffers {
        index: card.index,
        source: origin(cards, card, sources),
        cover_url: card.cover_url.clone(),
        fields,
    })
}

/// 来源的名字，后面接候选自己的编号；候选没带时用文件上的。
fn origin(cards: &Cards, card: &CandidateCard, sources: &[Source]) -> String {
    let number = sources
        .iter()
        .find(|source| source.label == card.source)
        .and_then(|source| {
            let known = || wanted_id(&Form::default(), source, cards.metadata());
            cards
                .given(card.index, &source.id_fields)
                .or_else(|| Some(known()).filter(|id| !id.is_empty()))
        });
    match number {
        Some(number) => format!("{} {number}", card.source),
        None => card.source.clone(),
    }
}

impl Cards<'_> {
    /// 候选自己带的编号。
    fn given(&self, index: usize, keys: &[String]) -> Option<String> {
        let candidate = self.candidate(index).ok()?;
        keys.iter()
            .filter_map(|key| Some(field_text(key, candidate.fields.get(key)?)))
            .find(|text| !text.is_empty())
    }
}
