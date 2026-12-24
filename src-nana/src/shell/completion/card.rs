//! 候选卡片：一条候选要补什么、能换什么，勾了哪些，要不要写进整组。
//!
//! 素材上空着的字段直接补；已经有值的逐项勾选才替换，默认不勾。
//! 同组的文件靠分组字段（`contributes.libraryKind.group.by`）聚在一起，只改一个文件的分组字段，它就离开这一组，
//! 所以这次写的字段里有分组字段时，默认把分组字段写给整组，其余字段只写当前文件。

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use super::candidate::{self, Candidate};
use super::cover;
use super::sources::Source;
use crate::backend::services::repository::{PluginManifest, candidate_field_vacant};
use crate::shell::ShellViewModel;
use crate::shell::field_labels::{field_label, field_text};
use crate::shell::group_list::{self, GroupRead};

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
}

impl CandidateCard {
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

/// 点了「写入」要写什么。
#[derive(Clone, Debug, PartialEq)]
pub(super) enum WritePlan {
    /// 只写当前文件。
    Single(BTreeMap<String, Value>),
    /// 当前文件写全部，同组其他文件只写分组字段。键是素材编号。
    Group(BTreeMap<String, BTreeMap<String, Value>>),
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

/// 值一样，或者写出来是同一行字（`12` 和 `"12"`），就没有什么可替换的。写不出字的对象按值比。
fn same(key: &str, old: Option<&Value>, new: &Value) -> bool {
    old.is_some_and(|old| {
        let text = field_text(key, new);
        old == new || (!text.is_empty() && field_text(key, old) == text)
    })
}

/// 当前文件的卡片要用的东西，读一次给所有卡片用。
pub(super) struct Cards<'a> {
    model: &'a ShellViewModel,
    metadata: &'a BTreeMap<String, Value>,
    filename: String,
    group_by: Vec<String>,
}

impl<'a> Cards<'a> {
    pub fn new(model: &'a ShellViewModel, metadata: &'a BTreeMap<String, Value>) -> Self {
        let path = model.inspect.open_path().unwrap_or_default();
        Self {
            model,
            metadata,
            filename: path.rsplit('/').next().unwrap_or(path).to_string(),
            group_by: group_by(model, metadata),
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
        self.listed()
            .into_iter()
            .enumerate()
            .filter(|(_, candidate)| {
                !crate::shell::lookup::shows_source(self.model, &candidate.source)
            })
            .map(|(index, candidate)| {
                let split = self.split(&candidate);
                let pick = self.pick(&split, &choice(choices, index, &candidate));
                (self.card(index, &candidate, split, sources), pick)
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
        }
    }

    fn pick(&self, split: &Split, choice: &Choice) -> CardPick {
        let chosen = self.chosen(split, choice);
        let moving = self.moving(&chosen);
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
        match group_list::members_of_current(self.model) {
            GroupRead::Waiting => pick.waiting = true,
            GroupRead::Failed => pick.unread = true,
            GroupRead::Members {
                group,
                others,
                companions,
                online,
            } if !others.is_empty() => {
                let names = moving
                    .iter()
                    .map(|key| field_label(key))
                    .collect::<Vec<_>>();
                let unit = match &group.unit {
                    Some(unit) if !companions => unit.as_str(),
                    _ => "个文件",
                };
                let this = match &group.unit {
                    Some(unit) => format!("这一{unit}"),
                    None => "这个文件".to_string(),
                };
                let left = match online {
                    0 => String::new(),
                    online => format!(
                        "另有 {online} 个在线条目改不了，会留在原来的{}。",
                        group.label
                    ),
                };
                pick.group = Some(GroupOffer {
                    below: below.to_string(),
                    title: format!("{}写进整个{}", names.join("、"), group.label),
                    note: format!(
                        "共 {} {unit}。只改{this}，它会离开现在的{}。{left}",
                        others.len() + 1,
                        group.label
                    ),
                    whole: !choice.alone,
                });
            }
            GroupRead::Members { .. } | GroupRead::Alone => {}
        }
        pick
    }

    /// 要写的字段里会让文件离开现在这一组的分组字段。
    fn moving<'k>(&self, chosen: &'k BTreeMap<String, Value>) -> Vec<&'k str> {
        in_order(chosen)
            .filter(|(key, value)| {
                self.group_by.contains(key)
                    && group_text(Some(value)) != group_text(self.metadata.get(*key))
            })
            .map(|(key, _)| key.as_str())
            .collect()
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
        !self.group_by.is_empty()
            && self.listed().iter().any(|candidate| {
                let split = self.split(candidate);
                !self.moving(&split.fills).is_empty() || !self.moving(&split.swaps).is_empty()
            })
    }

    /// 点「写入」要写什么。候选不在了、没有可写的，或者还在等同组成员时返回原因。
    pub fn plan(&self, choices: &Choices, index: usize) -> Result<WritePlan, String> {
        let candidate = self.candidate(index)?;
        let split = self.split(&candidate);
        let choice = choice(choices, index, &candidate);
        let pick = self.pick(&split, &choice);
        if pick.waiting {
            return Err("正在读取同组的文件，读完再写入".into());
        }
        if pick.unread {
            return Err("没读到同组的文件，已经重读，稍后再写入".into());
        }
        let mut chosen = self.chosen(&split, &choice);
        if chosen.is_empty() {
            return Err("没有要写入的字段".into());
        }
        let shared: BTreeMap<String, Value> = self
            .moving(&chosen)
            .into_iter()
            .map(|key| (key.to_string(), chosen[key].clone()))
            .collect();
        chosen.extend(split.cover);
        let (Some(true), GroupRead::Members { others, .. }, Some(current)) = (
            pick.group.map(|group| group.whole),
            group_list::members_of_current(self.model),
            self.model.inspect.current_asset_id(),
        ) else {
            return Ok(WritePlan::Single(chosen));
        };
        let mut patches: BTreeMap<_, _> = others
            .into_iter()
            .map(|asset_id| (asset_id, shared.clone()))
            .collect();
        patches.insert(current.to_string(), chosen);
        Ok(WritePlan::Group(patches))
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

    fn candidate(&self, index: usize) -> Result<Candidate, String> {
        let candidate = self.listed().into_iter().nth(index);
        candidate.ok_or_else(|| format!("候选已经变了：{index}"))
    }
}

/// 卡片上的一次勾选。
pub(super) enum Change {
    Replace(String, bool),
    Whole(bool),
}

/// 按卡片上的先后：标题在前，其余按字段名。
fn in_order(fields: &BTreeMap<String, Value>) -> impl Iterator<Item = (&String, &Value)> {
    let heading = |key: &str| matches!(key, "title" | "workTitle");
    let first = fields.iter().filter(move |(key, _)| heading(key));
    first.chain(fields.iter().filter(move |(key, _)| !heading(key)))
}

/// 当前素材这种类型的分组字段。第一个字段没有值就不成组，和后端一样。
fn group_by(model: &ShellViewModel, metadata: &BTreeMap<String, Value>) -> Vec<String> {
    let by = declared_group_by(model);
    let grouped = by
        .first()
        .is_some_and(|key| group_text(metadata.get(key)).is_some());
    if grouped { by } else { Vec::new() }
}

/// 类型插件声明的分组字段，不看素材上有没有值。
pub(super) fn declared_group_by(model: &ShellViewModel) -> Vec<String> {
    let Some(kind) = super::current_kind(model) else {
        return Vec::new();
    };
    let enabled = model.admin.plugins.iter().filter(|plugin| plugin.enabled);
    let by = enabled
        .filter_map(|plugin| plugin.contributes.get("libraryKind"))
        .find(|declared| declared.get("id").and_then(Value::as_str) == Some(&kind))
        .and_then(|declared| declared.pointer("/group/by"))
        .and_then(Value::as_array);
    by.into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect()
}

/// 归组时比的文字：去掉首尾空白，不分大小写；别的类型和空文字都算没有。
fn group_text(value: Option<&Value>) -> Option<String> {
    let text = match value? {
        Value::String(text) => text.trim().to_lowercase(),
        Value::Number(number) => number.to_string(),
        _ => return None,
    };
    (!text.is_empty()).then_some(text)
}
