//! 写分组字段会不会让文件离开现在的组，以及怎么写。候选卡片和「联网查信息」共用。
//!
//! 同组的文件靠分组字段（`contributes.libraryKind.group.by`）聚在一起，只改一个文件的分组字段，它就离开这一组。
//! 所以要写的字段里有分组字段、同组又还有别的文件时，问用户写进整组还是只写当前文件：
//! 写进整组时分组字段写给每个成员，其余字段只写当前文件，走批量编辑，能一起撤销。

use std::collections::BTreeMap;

use serde_json::Value;

use crate::shell::ShellViewModel;
use crate::shell::field_labels::{field_label, field_text};
use crate::shell::files::{NotePlace, write_fields};
use crate::shell::group_list::{self, GroupRead};

/// 要写什么。
#[derive(Clone, Debug, PartialEq)]
pub(in crate::shell) enum WritePlan {
    /// 只写当前文件。
    Single(BTreeMap<String, Value>),
    /// 当前文件写全部，同组其他文件只写分组字段。键是素材编号。
    Group(BTreeMap<String, BTreeMap<String, Value>>),
}

/// 写这些分组字段以前要不要问。
#[derive(Clone, Debug, PartialEq)]
pub(in crate::shell) enum GroupAsk {
    /// 不会离组，或者同组没有别的本地文件，直接写。
    Free,
    /// 还不知道同组有哪些文件，先不能写。
    Waiting,
    /// 同组的文件没读成，先不能写。
    Unread,
    /// 问要不要写进整组：标题和说明。
    Offer { title: String, note: String },
}

/// 正在看的素材怎么分组。
pub(in crate::shell) struct Grouping<'a> {
    model: &'a ShellViewModel,
    metadata: &'a BTreeMap<String, Value>,
    /// 分组字段；不成组时是空的。
    by: Vec<String>,
    /// 这种组叫什么：「专辑」「系列」。
    pub label: String,
}

impl<'a> Grouping<'a> {
    /// 第一个分组字段没有值就不成组，和后端一样。
    pub fn new(model: &'a ShellViewModel, metadata: &'a BTreeMap<String, Value>) -> Self {
        let (label, mut by) = declared(model).unwrap_or_default();
        let grouped = by
            .first()
            .is_some_and(|key| group_text(metadata.get(key)).is_some());
        // 手动合成的组不看这些字段，改了也不会离开。
        let manual = metadata
            .get("manualGroup")
            .is_some_and(|group| !group.is_null());
        if !grouped || manual {
            by.clear();
        }
        Self {
            model,
            metadata,
            by,
            label,
        }
    }

    /// 要写的字段里会让文件离开现在这一组的分组字段，标题在前，其余按字段名。
    pub fn moving<'k>(&self, chosen: &'k BTreeMap<String, Value>) -> Vec<&'k str> {
        in_order(chosen)
            .filter(|(key, value)| {
                self.by.contains(key)
                    && group_text(Some(value)) != group_text(self.metadata.get(*key))
            })
            .map(|(key, _)| key.as_str())
            .collect()
    }

    /// 写 `moving` 这几个分组字段以前要不要问。
    pub fn ask(&self, moving: &[&str]) -> GroupAsk {
        if moving.is_empty() {
            return GroupAsk::Free;
        }
        let (group, others, companions, online) = match group_list::members_of_current(self.model) {
            GroupRead::Waiting => return GroupAsk::Waiting,
            GroupRead::Failed => return GroupAsk::Unread,
            GroupRead::Members {
                group,
                others,
                companions,
                online,
            } if !others.is_empty() => (group, others, companions, online),
            GroupRead::Members { .. } | GroupRead::Alone => return GroupAsk::Free,
        };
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
        GroupAsk::Offer {
            title: format!("{}写进整个{}", labels(moving), group.label),
            note: format!(
                "共 {} {unit}。只改{this}，它会离开现在的{}。{left}",
                others.len() + 1,
                group.label
            ),
        }
    }

    /// 写 `chosen` 的计划。`whole` 是用户选了写进整组。还不知道同组有谁时返回原因。
    pub fn plan(&self, chosen: BTreeMap<String, Value>, whole: bool) -> Result<WritePlan, String> {
        let moving = self.moving(&chosen);
        match self.ask(&moving) {
            GroupAsk::Waiting => return Err("正在读取同组的文件，读完再写入".into()),
            GroupAsk::Unread => return Err("没读到同组的文件，已经重读，稍后再写入".into()),
            GroupAsk::Offer { .. } if whole => {}
            GroupAsk::Free | GroupAsk::Offer { .. } => return Ok(WritePlan::Single(chosen)),
        }
        let (GroupRead::Members { others, .. }, Some(current)) = (
            group_list::members_of_current(self.model),
            self.model.inspect.current_asset_id(),
        ) else {
            return Ok(WritePlan::Single(chosen));
        };
        let shared = moving
            .into_iter()
            .map(|key| (key.to_string(), chosen[key].clone()))
            .collect::<BTreeMap<_, _>>();
        let mut patches: BTreeMap<_, _> = others
            .into_iter()
            .map(|asset_id| (asset_id, shared.clone()))
            .collect();
        patches.insert(current.to_string(), chosen);
        Ok(WritePlan::Group(patches))
    }
}

/// 照计划写。写进整组走批量编辑，结果和「撤销」写在 `place`。没写时记日志、返回给用户看的原因；
/// 上一次没读成同组的文件时重读，读到了再让用户写。
pub(in crate::shell) fn write(
    model: &mut ShellViewModel,
    asset_id: &str,
    plan: Result<WritePlan, String>,
    place: NotePlace,
) -> Result<(), String> {
    let outcome = plan.and_then(|plan| match plan {
        WritePlan::Single(patch) => model
            .inspect
            .apply_metadata_patch(asset_id, patch)
            .map(|()| model.files.retire_fields(asset_id)),
        WritePlan::Group(patches) => write_fields(model, asset_id, patches, place),
    });
    if let Err(error) = &outcome {
        eprintln!("Nana 写入候选失败：{asset_id}：{error}");
        if matches!(group_list::members_of_current(model), GroupRead::Failed) {
            model.group_list.mark_stale();
        }
    }
    outcome
}

/// 值一样，或者写出来是同一行字（`12` 和 `"12"`），就没有什么可换的。写不出字的对象按值比。
pub(in crate::shell) fn same(key: &str, old: Option<&Value>, new: &Value) -> bool {
    old.is_some_and(|old| {
        let text = field_text(key, new);
        old == new || (!text.is_empty() && field_text(key, old) == text)
    })
}

/// 「专辑、专辑艺术家」。
pub(in crate::shell) fn labels(keys: &[&str]) -> String {
    let names = keys.iter().map(|key| field_label(key)).collect::<Vec<_>>();
    names.join("、")
}

/// 按卡片上的先后：标题在前，其余按字段名。
pub(super) fn in_order(
    fields: &BTreeMap<String, Value>,
) -> impl Iterator<Item = (&String, &Value)> {
    let heading = |key: &str| matches!(key, "title" | "workTitle");
    let first = fields.iter().filter(move |(key, _)| heading(key));
    first.chain(fields.iter().filter(move |(key, _)| !heading(key)))
}

/// 当前素材这种类型会不会成组，不看素材上有没有值。
pub(super) fn groups(model: &ShellViewModel) -> bool {
    declared(model).is_some_and(|(_, by)| !by.is_empty())
}

/// 类型插件声明的组名和分组字段。
fn declared(model: &ShellViewModel) -> Option<(String, Vec<String>)> {
    let kind = super::current_kind(model)?;
    let group = model
        .admin
        .plugins
        .iter()
        .filter(|plugin| plugin.enabled)
        .filter_map(|plugin| plugin.contributes.get("libraryKind"))
        .find(|declared| declared.get("id").and_then(Value::as_str) == Some(&kind))?
        .get("group")?;
    let label = group.get("label").and_then(Value::as_str);
    let by = group.get("by").and_then(Value::as_array);
    let by = by.into_iter().flatten().filter_map(Value::as_str);
    Some((
        label.unwrap_or("组").to_string(),
        by.map(str::to_string).collect(),
    ))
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
