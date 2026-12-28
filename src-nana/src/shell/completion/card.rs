//! 候选卡片：一条候选要补什么、能换什么，勾了哪些，要不要写进整组。
//!
//! 素材上空着的字段直接补；已经有值的逐项勾选才替换，默认不勾。
//! 这次写的字段里有分组字段时，默认把分组字段写给整组（见 `completion/grouping.rs`）。

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use super::candidate::{self, Candidate};
use super::cover;
use super::grouping::{GroupAsk, Grouping, WritePlan, in_order, same};
use super::sources::Source;
use crate::backend::services::repository::{PluginManifest, candidate_field_vacant};
use crate::shell::ShellViewModel;
use crate::shell::field_labels::{field_label, field_text};

/// 用户在一张卡片上的选择。候选变了就作废，免得勾选落到别的候选上。
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Choice {
    candidate: Candidate,
    /// 勾了替换的字段，和勾的时候的旧值：旧值变了就不算勾过，不会换掉用户没看过的值。
    replace: BTreeMap<String, Value>,
    /// 分组字段只写当前文件，不写整组。
    alone: bool,
}

impl Choice {
    fn new(candidate: &Candidate) -> Self {
        Self {
            candidate: candidate.clone(),
            replace: BTreeMap::new(),
            alone: false,
        }
    }
}

/// 各张卡片上的选择，键是候选的序号。
pub(super) type Choices = BTreeMap<usize, Choice>;

/// 这张卡片上的选择；没动过，或者是给别的候选选的，都是默认的。
fn choice(choices: &Choices, index: usize, candidate: &Candidate) -> Choice {
    choices
        .get(&index)
        .filter(|choice| choice.candidate == *candidate)
        .cloned()
        .unwrap_or_else(|| Choice::new(candidate))
}

/// 直接补上的一个字段。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct FillRow {
    pub key: String,
    pub label: String,
    pub value: String,
}

/// 勾选后替换的一个字段。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct SwapRow {
    pub key: String,
    pub label: String,
    pub old: String,
    pub new: String,
}

/// 一张候选卡片上不随勾选变的内容，变了整张重建。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct CandidateCard {
    pub index: usize,
    pub title: String,
    /// 来源的名字。
    pub source: String,
    pub fills: Vec<FillRow>,
    pub swaps: Vec<SwapRow>,
    pub skipped: Vec<String>,
    /// 除了封面还有能写的字段；没有时不出「写入」。
    pub writable: bool,
    pub cover_url: Option<String>,
    /// 这个来源不止一条候选，要写出作品名才分得清。
    pub sibling: bool,
}

impl CandidateCard {
    /// 只补一两个空字段，一句话说得完。同一来源还有别的候选时不用一句话，免得分不清是哪部作品。
    pub fn brief(&self) -> bool {
        (1..=2).contains(&self.fills.len())
            && !self.sibling
            && self.swaps.is_empty()
            && self.skipped.is_empty()
            && self.fills.iter().all(|row| row.value.chars().count() <= 24)
    }

    /// 能写的字段文件上都已经是这些值。
    pub fn applied(&self) -> bool {
        self.fills.is_empty() && self.swaps.is_empty()
    }
}

/// 卡片上跟着勾选变的部分。卡片不重建，键盘焦点留在勾选框上。
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct CardPick {
    pub replace: BTreeSet<String>,
    /// 点「写入」会写几个字段。
    pub count: usize,
    pub group: Option<GroupOffer>,
    /// 还不知道同组有哪些文件，先不能写。
    pub waiting: bool,
    /// 同组的文件没读成：点「写入」会重读，不会写。
    pub unread: bool,
}

/// 「写进整组」：这次要写的字段里有分组字段，而且同组还有别的文件。
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct GroupOffer {
    /// 排在哪个字段下面：这次要写的最后一个分组字段。
    pub below: String,
    pub title: String,
    pub note: String,
    pub whole: bool,
}

/// 一条候选对着现在的元数据分好的字段。
struct Split {
    fills: BTreeMap<String, Value>,
    swaps: BTreeMap<String, Value>,
    /// 封面有自己的按钮，不列成一行；空着时跟着一起写。
    cover: BTreeMap<String, Value>,
    skipped: Vec<String>,
    /// 除了封面还有能写的字段。
    writable: bool,
    cover_url: Option<String>,
}

fn split(
    candidate: &Candidate,
    plugins: &[PluginManifest],
    metadata: &BTreeMap<String, Value>,
    filename: &str,
) -> Split {
    let (patch, skipped) = candidate.patch(plugins);
    let cover_url = cover::remote_cover(&patch);
    let mut split = Split {
        fills: BTreeMap::new(),
        swaps: BTreeMap::new(),
        cover: BTreeMap::new(),
        skipped,
        writable: false,
        cover_url,
    };
    for (key, value) in patch {
        let vacant = candidate_field_vacant(metadata, filename, &key);
        if split.cover_url.is_some() && matches!(key.as_str(), "cover" | "coverUrl") {
            if vacant {
                split.cover.insert(key, value);
            }
            continue;
        }
        split.writable = true;
        if vacant {
            split.fills.insert(key, value);
        } else if !same(&key, metadata.get(&key), &value) {
            split.swaps.insert(key, value);
        }
    }
    split
}

/// 当前文件的卡片要用的东西，读一次给所有卡片用。
pub(super) struct Cards<'a> {
    model: &'a ShellViewModel,
    metadata: &'a BTreeMap<String, Value>,
    filename: String,
    grouping: Grouping<'a>,
}

impl<'a> Cards<'a> {
    pub fn new(model: &'a ShellViewModel, metadata: &'a BTreeMap<String, Value>) -> Self {
        let path = model.inspect.open_path().unwrap_or_default();
        Self {
            model,
            metadata,
            filename: path.rsplit('/').next().unwrap_or(path).to_string(),
            grouping: Grouping::new(model, metadata),
        }
    }

    fn listed(&self) -> Vec<Candidate> {
        candidate::listed(self.metadata, &self.model.admin.plugins)
    }

    fn split(&self, candidate: &Candidate) -> Split {
        split(
            candidate,
            &self.model.admin.plugins,
            self.metadata,
            &self.filename,
        )
    }

    /// 每张卡片的内容和它现在的选择。
    /// 联网查到的在详情卡上面单独列，这里不重复；序号照整份列表，写入时才认得对。
    pub fn project(&self, sources: &[Source], choices: &Choices) -> Vec<(CandidateCard, CardPick)> {
        let listed = self.listed();
        let count = |source: &str| listed.iter().filter(|one| one.source == source).count();
        listed
            .iter()
            .enumerate()
            .filter(|(_, candidate)| {
                !crate::shell::lookup::shows_source(self.model, &candidate.source)
            })
            .map(|(index, candidate)| {
                let split = self.split(candidate);
                let pick = self.pick(&split, &choice(choices, index, candidate));
                let mut card = self.card(index, candidate, split, sources);
                card.sibling = count(&candidate.source) > 1;
                (card, pick)
            })
            .collect()
    }

    fn card(
        &self,
        index: usize,
        candidate: &Candidate,
        split: Split,
        sources: &[Source],
    ) -> CandidateCard {
        let title = ["workTitle", "title"]
            .into_iter()
            .filter_map(|key| Some((key, candidate.fields.get(key)?)))
            .map(|(key, value)| field_text(key, value))
            .find(|title| !title.is_empty());
        let source = sources
            .iter()
            .find(|source| !source.name.is_empty() && source.name == candidate.source)
            .map_or(candidate.source.as_str(), |source| source.label.as_str());
        CandidateCard {
            index,
            title: title.unwrap_or_else(|| "候选".into()),
            source: source.to_string(),
            fills: in_order(&split.fills)
                .map(|(key, value)| FillRow {
                    key: key.clone(),
                    label: field_label(key).to_string(),
                    value: field_text(key, value),
                })
                .collect(),
            swaps: in_order(&split.swaps)
                .map(|(key, value)| SwapRow {
                    key: key.clone(),
                    label: field_label(key).to_string(),
                    old: field_text(key, &self.metadata[key]),
                    new: field_text(key, value),
                })
                .collect(),
            skipped: split.skipped,
            writable: split.writable,
            cover_url: split.cover_url,
            sibling: false,
        }
    }

    fn pick(&self, split: &Split, choice: &Choice) -> CardPick {
        let chosen = self.chosen(split, choice);
        let moving = self.grouping.moving(&chosen);
        let mut pick = CardPick {
            count: chosen.len(),
            replace: self.ticked(split, choice).cloned().collect(),
            ..CardPick::default()
        };
        // 卡片上先列补空的，再列替换的，排在最后的分组字段下面放「写进整组」。
        let below = moving
            .iter()
            .rfind(|key| split.swaps.contains_key(**key))
            .or(moving.last());
        let Some(below) = below else {
            return pick;
        };
        match self.grouping.ask(&moving) {
            GroupAsk::Free => {}
            GroupAsk::Waiting => pick.waiting = true,
            GroupAsk::Unread => pick.unread = true,
            GroupAsk::Offer { title, note } => {
                pick.group = Some(GroupOffer {
                    below: below.to_string(),
                    title,
                    note,
                    whole: !choice.alone,
                });
            }
        }
        pick
    }

    /// 勾了替换、而且旧值还是勾的时候那个。
    fn ticked<'k>(
        &'k self,
        split: &'k Split,
        choice: &'k Choice,
    ) -> impl Iterator<Item = &'k String> {
        split.swaps.keys().filter(move |key| {
            let seen = choice.replace.get(*key);
            seen.is_some() && seen == self.metadata.get(*key)
        })
    }

    /// 补空的和勾了替换的。
    fn chosen(&self, split: &Split, choice: &Choice) -> BTreeMap<String, Value> {
        let mut chosen = split.fills.clone();
        let ticked = self.ticked(split, choice);
        chosen.extend(ticked.map(|key| (key.clone(), split.swaps[key].clone())));
        chosen
    }

    /// 有没有候选会动到分组字段，动了就要知道同组有哪些文件。
    pub fn touches_group(&self) -> bool {
        self.listed().iter().any(|candidate| {
            let split = self.split(candidate);
            [&split.fills, &split.swaps]
                .iter()
                .any(|fields| !self.grouping.moving(fields).is_empty())
        })
    }

    /// 点「写入」要写什么。候选不在了、没有可写的，或者还在等同组成员时返回原因。
    pub fn plan(&self, choices: &Choices, index: usize) -> Result<WritePlan, String> {
        let candidate = self.candidate(index)?;
        let split = self.split(&candidate);
        let choice = choice(choices, index, &candidate);
        let mut chosen = self.chosen(&split, &choice);
        if chosen.is_empty() {
            return Err("没有要写入的字段".into());
        }
        chosen.extend(split.cover);
        self.grouping.plan(chosen, !choice.alone)
    }

    /// 在现在的选择上改一处。
    pub fn change(
        &self,
        choices: &mut Choices,
        index: usize,
        change: Change,
    ) -> Result<(), String> {
        let candidate = self.candidate(index)?;
        let mut next = choice(choices, index, &candidate);
        match change {
            Change::Replace(key, true) => {
                let old = self.metadata.get(&key).cloned().unwrap_or_default();
                next.replace.insert(key, old);
            }
            Change::Replace(key, false) => {
                next.replace.remove(&key);
            }
            Change::Whole(whole) => next.alone = !whole,
        }
        choices.insert(index, next);
        Ok(())
    }

    /// 只写这条候选的一个字段；是分组字段时写进整组。
    pub fn plan_field(&self, index: usize, key: &str) -> Result<WritePlan, String> {
        self.grouping.plan(self.field(index, key)?, true)
    }

    /// 这个字段现在能写。没读成同组的文件时也让点，点了会重读。
    pub(super) fn writes_now(&self, index: usize, key: &str) -> bool {
        self.field(index, key).is_ok_and(|field| {
            let moving = self.grouping.moving(&field);
            self.grouping.ask(&moving) != GroupAsk::Waiting
        })
    }

    fn field(&self, index: usize, key: &str) -> Result<BTreeMap<String, Value>, String> {
        let split = self.split(&self.candidate(index)?);
        let value = split.fills.get(key).or_else(|| split.swaps.get(key));
        let value = value.ok_or_else(|| format!("候选里没有要写的字段：{key}"))?;
        Ok(BTreeMap::from([(key.to_string(), value.clone())]))
    }

    pub(super) fn metadata(&self) -> &BTreeMap<String, Value> {
        self.metadata
    }

    pub(super) fn candidate(&self, index: usize) -> Result<Candidate, String> {
        let candidate = self.listed().into_iter().nth(index);
        candidate.ok_or_else(|| format!("候选已经变了：{index}"))
    }
}

/// 卡片上的一次勾选。
pub(super) enum Change {
    Replace(String, bool),
    Whole(bool),
}
