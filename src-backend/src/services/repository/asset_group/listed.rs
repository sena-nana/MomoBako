//! 结果清单里的成组：组内信息先随搜索索引存好，列的时候不用再读元数据。

use super::*;
use crate::services::repository::whole_folder::WholeFolders;

/// 一件素材的组内信息。
pub(in super::super) struct GroupSeed(Seed);

/// 存进索引的部分。组的叫法和量词跟着类型清单走，清单变了索引会重建，但仍在读取时取，免得每行重复一遍。
#[derive(Serialize, Deserialize)]
struct StoredSeed {
    key: String,
    title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    subtitle: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    order: Vec<Option<OrderValue>>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    manual: bool,
}

impl GroupSeed {
    /// 照插件的规则自动成的组：编号和标题。用户手动合成的没有。
    pub(in super::super) fn automatic(&self) -> Option<(&str, &str)> {
        (!self.0.manual).then_some((self.0.key.as_str(), self.0.title.as_str()))
    }

    /// 存进索引的写法。
    pub(in super::super) fn stored(&self) -> Result<String, serde_json::Error> {
        let seed = &self.0;
        serde_json::to_string(&StoredSeed {
            key: seed.key.clone(),
            title: seed.title.clone(),
            subtitle: seed.subtitle.clone(),
            order: seed.order.clone(),
            manual: seed.manual,
        })
    }
}

/// 一次查询的结果里都有哪些组，和每一行在哪一组。
pub(in super::super) struct ListedGroups {
    /// 按第一次出现的先后。
    pub(in super::super) groups: Vec<EntryListGroup>,
    /// 每个有组的行：行号、第几组、组内次序。
    pub(in super::super) places: Vec<(usize, EntryRowGroup)>,
}

impl AssetKinds {
    /// 有没有哪种类型的组是连续编号的，没有就不用算缺号。
    pub(in super::super) fn numbers_groups(&self) -> bool {
        let mut rules = self.kinds.iter().filter_map(|kind| kind.group.as_ref());
        rules.any(|rule| rule.unit.is_some())
    }

    pub(in super::super) fn group_seed(
        &self,
        path: &str,
        kind: Option<&str>,
        metadata: &BTreeMap<String, serde_json::Value>,
    ) -> Option<GroupSeed> {
        self.seed(path, kind, metadata).map(GroupSeed)
    }

    /// 从索引里的写法读回来。
    pub(in super::super) fn read_group_seed(
        &self,
        kind: Option<&str>,
        stored: &str,
    ) -> Result<Option<GroupSeed>, serde_json::Error> {
        let stored = serde_json::from_str::<StoredSeed>(stored)?;
        if stored.manual {
            return Ok(Some(GroupSeed(Seed::manual(stored.key, stored.title))));
        }
        Ok(self.rule(kind).map(|rule| {
            GroupSeed(Seed {
                key: stored.key,
                label: rule.label.clone(),
                title: stored.title,
                subtitle: stored.subtitle,
                order: stored.order,
                units: rule.unit.as_ref().map(Units::words).unwrap_or_default(),
                noun: rule.noun.clone(),
                manual: false,
            })
        }))
    }
}

/// 把结果里的成员归成组。`members` 是行号和组内信息，行号从小到大；`path_of` 取那一行的路径。
/// `others` 是没有命中、但有组的素材的路径和组内信息，只用来算缺号。
///
/// 标题和说明取最先列出来的那个成员的，折起来的卡片画的就是它。缺号按整个资源库算，
/// 不然只列出一部分时会把没列出来的说成缺；藏在整件文件夹里面的不算。
pub(in super::super) fn list_groups<'a>(
    members: Vec<(usize, GroupSeed)>,
    path_of: impl Fn(usize) -> &'a str,
    others: Vec<(String, GroupSeed)>,
    whole: &WholeFolders,
) -> ListedGroups {
    let visible = |path: &str| !whole.hides(path, "");
    let mut unlisted: HashMap<String, Vec<Seed>> = HashMap::new();
    for (path, GroupSeed(seed)) in others {
        if visible(&path) {
            unlisted.entry(seed.key.clone()).or_default().push(seed);
        }
    }
    let members = members
        .into_iter()
        .map(|(row, seed)| ((row, path_of(row)), seed.0))
        .collect();
    let mut found = ordered_groups(members, |(_, path)| path)
        .into_iter()
        .map(|members| (members.iter().map(|((row, _), _)| *row).min(), members))
        .collect::<Vec<_>>();
    found.sort_by_key(|(first, _)| *first);
    let mut listed = ListedGroups {
        groups: Vec::with_capacity(found.len()),
        places: Vec::new(),
    };
    for (index, (first, members)) in found.into_iter().enumerate() {
        let unit = group_unit(members.iter().map(|(_, seed)| seed));
        let count = members.len();
        let mut missing = Vec::new();
        if unit.is_some() {
            let key = members.first().map(|(_, seed)| seed.key.as_str());
            let rest = key.and_then(|key| unlisted.get(key));
            let shown = members.iter().filter(|((_, path), _)| visible(path));
            let shown = shown.map(|(_, seed)| seed);
            missing = missing_numbers(shown.chain(rest.into_iter().flatten()));
        }
        let mut lead = None;
        for (at, ((row, _), seed)) in members.into_iter().enumerate() {
            let position = at + 1;
            listed.places.push((row, EntryRowGroup { index, position }));
            if Some(row) == first {
                lead = Some(seed);
            }
        }
        listed.groups.extend(lead.map(|seed| EntryListGroup {
            key: seed.key,
            label: seed.label,
            title: seed.title,
            subtitle: seed.subtitle,
            count,
            unit,
            noun: seed.noun,
            missing,
        }));
    }
    listed
}
