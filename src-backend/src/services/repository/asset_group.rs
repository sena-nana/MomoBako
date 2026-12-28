//! 成组素材：把同一张专辑、同一季番剧的文件标成一组。
//!
//! 规则由类型插件在 `contributes.libraryKind.group` 里声明。组在读取时算，不落库；
//! 每个文件仍是独立素材，所以移动、改元数据和撤销都不需要为组另做一套。
//! 用户手动合成的组写在元数据 `manualGroup` 里，不限类型，优先于插件的规则。

use std::collections::BTreeSet;

use super::progress::load_shown_progress;
use super::*;

mod listed;
mod manual;
mod order;

pub(super) use listed::{list_groups, GroupSeed};
pub(super) use manual::ManualGroupWrite;
use order::{compare_order, OrderValue};
pub(super) use order::{natural_cmp, natural_key};

/// 手动合成的组：`{ id, title }`，编号相同就是同组。
pub(super) const MANUAL_GROUP_KEY: &str = "manualGroup";
/// 手动合成的组的叫法。
const MANUAL_GROUP_LABEL: &str = "组";

/// `contributes.libraryKind.group`。除 `label` 和 `unit` 外都是元数据字段名。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct GroupRule {
    label: String,
    /// 全部相等才算同组；第一个没有值就不成组。
    by: Vec<String>,
    title: String,
    #[serde(default)]
    subtitle: Option<String>,
    #[serde(default)]
    order: Vec<String>,
    /// 列出成员时用哪个字段当成员的标题，没写或没有值时用文件名。
    #[serde(default)]
    member_title: Option<String>,
    /// 列出成员时还要写的几个字段，比如平台和安装方式。
    #[serde(default)]
    member_note: Vec<String>,
    /// 说有几个成员时用的词，例如「个版本」。
    #[serde(default)]
    noun: Option<String>,
    /// 写了量词，就是说排序字段给成员连续编号。
    #[serde(default)]
    unit: Option<Units>,
    /// 只有放在同一个文件夹里的才算一组。
    #[serde(default)]
    same_folder: bool,
}

/// 编号的量词：一个词说的是第一个排序字段，几个词依次对应前几个排序字段。
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum Units {
    One(String),
    Each(Vec<String>),
}

impl Units {
    fn words(&self) -> Vec<String> {
        match self {
            Self::One(word) => vec![word.clone()],
            Self::Each(words) => words.clone(),
        }
    }
}

impl GroupRule {
    pub(super) fn parse(plugin_id: &str, raw: Option<&serde_json::Value>) -> Option<Self> {
        match serde_json::from_value::<Self>(raw?.clone()) {
            Ok(rule) if rule.by.is_empty() || rule.label.trim().is_empty() => {
                report_bad_declaration(&format!(
                    "插件 {plugin_id} 的 libraryKind.group 没有写 by 或 label，忽略"
                ));
                None
            }
            Ok(rule) => Some(rule),
            Err(error) => {
                report_bad_declaration(&format!(
                    "插件 {plugin_id} 的 libraryKind.group 读不出来：{error}"
                ));
                None
            }
        }
    }
}

/// 一个素材的组内信息，还没有算总数和次序。
struct Seed {
    key: String,
    label: String,
    title: String,
    subtitle: Option<String>,
    order: Vec<Option<OrderValue>>,
    /// 前几个排序字段各自的量词；没有声明连续编号时是空的。
    units: Vec<String>,
    noun: Option<String>,
    /// 用户手动合成的。
    manual: bool,
}

impl Seed {
    fn manual(key: String, title: String) -> Self {
        Self {
            key,
            label: MANUAL_GROUP_LABEL.to_string(),
            title,
            subtitle: None,
            order: Vec::new(),
            units: Vec::new(),
            noun: None,
            manual: true,
        }
    }

    /// 这个成员按哪个字段编号：有值的里面最靠后的一个。既写了第 2 卷又写了第 9 话的是第 9 话。
    fn numbered_by(&self) -> Option<(&str, &OrderValue)> {
        self.units
            .iter()
            .zip(&self.order)
            .rev()
            .find_map(|(unit, value)| Some((unit.as_str(), value.as_ref()?)))
    }

    /// 编号和它的量词，不是整数时没有。
    fn number(&self) -> Option<(i64, &str)> {
        match self.numbered_by()? {
            (unit, OrderValue::Number(number)) if number.fract() == 0.0 && number.abs() < 1e9 => {
                Some((*number as i64, unit))
            }
            _ => None,
        }
    }
}

/// 整组的量词。只声明了一个时就是它；声明了几个时，有编号的成员用的都是同一个才算，卷和话混着的没有。
fn group_unit<'a>(members: impl Iterator<Item = &'a Seed>) -> Option<String> {
    let mut shared: Option<&str> = None;
    for seed in members {
        if let [only] = seed.units.as_slice() {
            return Some(only.clone());
        }
        let Some((unit, _)) = seed.numbered_by() else {
            continue;
        };
        if shared.is_some_and(|shared| shared != unit) {
            return None;
        }
        shared = Some(unit);
    }
    shared.map(str::to_string)
}

/// 能归组的条目：目录和智能文件夹的行、搜索命中。
pub(super) trait Groupable {
    fn group_path(&self) -> &str;
    fn group_kind(&self) -> Option<&str>;
    fn group_metadata(&self) -> &BTreeMap<String, serde_json::Value>;
    fn group_mut(&mut self) -> &mut Option<AssetGroup>;
}

macro_rules! groupable {
    ($type:ty) => {
        impl Groupable for $type {
            fn group_path(&self) -> &str {
                &self.path
            }
            fn group_kind(&self) -> Option<&str> {
                self.asset_kind.as_deref()
            }
            fn group_metadata(&self) -> &BTreeMap<String, serde_json::Value> {
                &self.metadata
            }
            fn group_mut(&mut self) -> &mut Option<AssetGroup> {
                &mut self.asset_group
            }
        }
    };
}

groupable!(FileBrowserEntry);

/// 组的一个成员：路径和它的组内信息。
type Member = (String, Seed);

/// 从库里读出的一个候选组员。
struct GroupAsset {
    /// 代表整个文件夹时那个文件夹的名字。
    folder_name: Option<String>,
    asset_id: String,
    path: String,
    extension: String,
    is_virtual: bool,
    size_bytes: u64,
    modified_at: String,
    kind: Option<String>,
    metadata: BTreeMap<String, serde_json::Value>,
}

impl GroupAsset {
    fn into_member(
        self,
        rule: Option<&GroupRule>,
        number: Option<(i64, String)>,
        progress: &mut HashMap<String, AssetProgress>,
    ) -> AssetGroupMember {
        let filename = self.path.rsplit('/').next().unwrap_or_default();
        let stem = filename.rsplit_once('.').map_or(filename, |(stem, _)| stem);
        let stem = self.folder_name.as_deref().unwrap_or(stem);
        let title = rule
            .and_then(|rule| rule.member_title.as_ref())
            .and_then(|field| self.metadata.get(field))
            .and_then(text_of)
            // 扫描时种下的标题就是文件名，不当成用户写的。
            .filter(|title| title != filename)
            .unwrap_or_else(|| stem.to_string());
        let noted = rule.into_iter().flat_map(|rule| &rule.member_note);
        let noted = noted.filter_map(|field| {
            let value = self.metadata.get(field)?;
            Some((field.clone(), value.clone()))
        });
        let note = noted.collect();
        let duration_ms = ["durationMs", "trackDurationMs"]
            .iter()
            .filter_map(|key| self.metadata.get(*key))
            .find_map(positive_ms);
        let progress = progress.remove(&self.asset_id);
        let (number, unit) = number.unzip();
        AssetGroupMember {
            title,
            note,
            modified_at: self.modified_at,
            number,
            unit,
            duration_ms: duration_ms
                .or_else(|| progress.as_ref().and_then(|progress| progress.duration_ms)),
            progress,
            // 由 `query::list_group_members` 补上。
            thumbnail_path: None,
            asset_id: self.asset_id,
            path: self.path,
            extension: self.extension,
            is_virtual: self.is_virtual,
            size_bytes: self.size_bytes,
        }
    }
}

/// 大于零的毫秒数，数字和数字文字都认。
fn positive_ms(value: &serde_json::Value) -> Option<u64> {
    let number = match value {
        serde_json::Value::Number(number) => number.as_f64()?,
        serde_json::Value::String(text) => text.trim().parse().ok()?,
        _ => return None,
    };
    (number.is_finite() && number >= 1.0).then_some(number.round() as u64)
}

impl AssetKinds {
    fn seed(
        &self,
        path: &str,
        kind: Option<&str>,
        metadata: &BTreeMap<String, serde_json::Value>,
    ) -> Option<Seed> {
        let manual = metadata
            .get(MANUAL_GROUP_KEY)
            .and_then(|group| Some((group, field_text(MANUAL_GROUP_KEY, group)?)));
        if let Some((group, id)) = manual {
            return Some(Seed::manual(
                serde_json::json!(["manual", id]).to_string(),
                group.get("title").and_then(text_of).unwrap_or_default(),
            ));
        }
        let rule = self.rule(kind)?;
        let value = |field: &String| metadata.get(field).and_then(text_of);
        let first = value(&rule.by[0])?;
        let parts = rule
            .by
            .iter()
            .map(|field| {
                value(field)
                    .map(|text| text.to_lowercase())
                    .unwrap_or_default()
            })
            .collect::<Vec<_>>();
        let key = if rule.same_folder {
            let folder = path.rsplit_once('/').map_or("", |(folder, _)| folder);
            serde_json::json!([kind, parts, folder])
        } else {
            serde_json::json!([kind, parts])
        };
        Some(Seed {
            key: key.to_string(),
            label: rule.label.clone(),
            title: value(&rule.title).unwrap_or(first),
            subtitle: rule.subtitle.as_ref().and_then(value),
            order: rule
                .order
                .iter()
                .map(|field| metadata.get(field).and_then(OrderValue::read))
                .collect(),
            units: rule.unit.as_ref().map(Units::words).unwrap_or_default(),
            noun: rule.noun.clone(),
            manual: false,
        })
    }

    /// 给整个范围都在手里的条目写上所属的组。要在截断之前调用，总数才对。
    pub(super) fn attach_groups<T: Groupable>(&self, items: &mut [T]) {
        let members = items
            .iter()
            .filter_map(|item| {
                let seed =
                    self.seed(item.group_path(), item.group_kind(), item.group_metadata())?;
                Some((item.group_path().to_string(), seed))
            })
            .collect();
        let mut groups = number_members(members);
        for item in items {
            let group = groups.remove(item.group_path());
            *item.group_mut() = group;
        }
    }

    /// 给目录的一页条目写上所属的组，总数和次序按整个目录算。
    ///
    /// 算法：只取这一页出现过的组。先按各类型的查找字段在库里挑出目录直属文件的候选，
    /// 再读候选的全部元数据判定类型和组，避免每翻一页都把整个目录的元数据读一遍。
    pub(super) fn attach_directory_groups(
        &self,
        connection: &Connection,
        repo_id: &LibraryKey,
        directory: &str,
        whole: &WholeFolders,
        entries: &mut [FileBrowserEntry],
    ) -> Result<(), rusqlite::Error> {
        let wanted = self.group_values(entries.iter());
        let members = self.load_members(connection, repo_id, Some(directory), whole, &wanted)?;
        let mut groups = number_members(members);
        for entry in entries {
            entry.asset_group = groups.remove(&entry.path);
        }
        Ok(())
    }

    /// 给已经成组的条目写上缺号，按整个资源库里的同组成员算。
    ///
    /// 列表可能只有一组里的一部分：按标签、格式收窄了，或者同一季分在几个目录。
    /// 只看列表会把没列出来的说成缺。组没有声明连续编号时不查库。
    pub(super) fn attach_library_gaps<T: Groupable>(
        &self,
        connection: &Connection,
        repo_id: &LibraryKey,
        items: &mut [T],
    ) -> Result<(), rusqlite::Error> {
        let numbered = items.iter_mut().filter_map(|item| {
            let numbered = item.group_mut().as_ref()?.unit.is_some();
            numbered.then_some(&*item)
        });
        let wanted = self.group_values(numbered);
        if wanted.is_empty() {
            return Ok(());
        }
        let whole = WholeFolders::load(connection, repo_id, self)?;
        let members = self.load_members(connection, repo_id, None, &whole, &wanted)?;
        let mut by_key: HashMap<String, Vec<Seed>> = HashMap::new();
        for (_, seed) in members {
            by_key.entry(seed.key.clone()).or_default().push(seed);
        }
        let gaps = by_key
            .into_iter()
            .map(|(key, seeds)| (key, missing_numbers(seeds.iter())))
            .collect::<HashMap<_, _>>();
        for group in items
            .iter_mut()
            .filter_map(|item| item.group_mut().as_mut())
        {
            group.missing = gaps.get(&group.key).cloned().unwrap_or_default();
        }
        Ok(())
    }

    /// 一个素材所在的组和它在整个资源库里的全部成员。没有分组字段，或者只有它自己时没有。
    pub(super) fn group_members(
        &self,
        connection: &Connection,
        repo_id: &LibraryKey,
        asset_id: &str,
    ) -> Result<Option<AssetGroupMembers>, rusqlite::Error> {
        let Some(summary) = load_asset_summary(connection, repo_id, asset_id)? else {
            return Ok(None);
        };
        let ids = [asset_id.to_string()];
        let metadata = load_metadata_maps_for_assets(connection, &ids)?
            .remove(asset_id)
            .unwrap_or_default();
        let kind = self.resolve(&summary.extension, &metadata);
        let Some(own) = self.seed(&summary.path, kind.as_deref(), &metadata) else {
            return Ok(None);
        };
        let wanted = self
            .lookup_value(kind.as_deref(), &metadata)
            .map(|(field, value)| (field, HashSet::from([value])))
            .into_iter()
            .collect::<BTreeMap<_, _>>();
        let whole = WholeFolders::load(connection, repo_id, self)?;
        let mut found = self
            .load_group_assets(connection, repo_id, None, &whole, &wanted)?
            .into_iter()
            .filter_map(|asset| {
                let seed = self.seed(&asset.path, asset.kind.as_deref(), &asset.metadata)?;
                (seed.key == own.key).then_some((seed, asset))
            })
            .collect::<Vec<_>>();
        if found.len() < 2 {
            return Ok(None);
        }
        found.sort_by(|(left, left_asset), (right, right_asset)| {
            compare_order(&left.order, &right.order)
                .then_with(|| natural_cmp(&left_asset.path, &right_asset.path))
        });
        let ids = found
            .iter()
            .map(|(_, asset)| asset.asset_id.clone())
            .collect::<Vec<_>>();
        let mut progress = load_shown_progress(connection, &ids)?;
        let position = found
            .iter()
            .position(|(_, asset)| asset.asset_id == asset_id)
            .map_or(0, |index| index + 1);
        let (seeds, mut assets): (Vec<_>, Vec<_>) = found.into_iter().unzip();
        for asset in &mut assets {
            if let Some((name, totals)) = whole.name_and_totals(connection, repo_id, &asset.path)? {
                asset.folder_name = Some(name);
                asset.size_bytes = totals.size_bytes.try_into().unwrap_or_default();
                if let Some(modified_at) = totals.modified_at {
                    asset.modified_at = modified_at;
                }
            }
        }
        let group = AssetGroup {
            key: own.key,
            label: own.label,
            title: own.title,
            subtitle: own.subtitle,
            count: seeds.len(),
            position,
            unit: group_unit(seeds.iter()),
            noun: own.noun,
            missing: missing_numbers(seeds.iter()),
        };
        let members = seeds
            .iter()
            .zip(assets)
            .map(|(seed, asset)| {
                let rule = self.rule(asset.kind.as_deref());
                let number = seed
                    .number()
                    .map(|(number, unit)| (number, unit.to_string()));
                asset.into_member(rule, number, &mut progress)
            })
            .collect();
        Ok(Some(AssetGroupMembers { group, members }))
    }

    fn rule(&self, kind: Option<&str>) -> Option<&GroupRule> {
        self.kinds
            .iter()
            .find(|item| Some(item.id.as_str()) == kind)?
            .group
            .as_ref()
    }

    /// 在库里找同组素材用的字段和它小写的值；手动合成的组看 `manualGroup`。
    ///
    /// 用分组字段里当标题的那个，它最能分开：影视先看季，按「第 1 季」找会把所有剧的第一季都读出来。
    /// 它没有值时退回首个分组字段。同组的素材这些字段都相等，所以各自选出来的是同一个。
    fn lookup_value(
        &self,
        kind: Option<&str>,
        metadata: &BTreeMap<String, serde_json::Value>,
    ) -> Option<(&str, String)> {
        let value = |field: &str| {
            let text = field_text(field, metadata.get(field)?)?;
            Some(text.to_lowercase())
        };
        if let Some(id) = value(MANUAL_GROUP_KEY) {
            return Some((MANUAL_GROUP_KEY, id));
        }
        let rule = self.rule(kind)?;
        let first = value(&rule.by[0])?;
        let titled = rule.by.contains(&rule.title).then_some(&rule.title);
        titled
            .and_then(|field| Some((field.as_str(), value(field)?)))
            .or(Some((rule.by[0].as_str(), first)))
    }

    /// 这些条目的查找字段出现过哪些值，按字段名收集。
    fn group_values<'a, T: Groupable + 'a>(
        &self,
        items: impl Iterator<Item = &'a T>,
    ) -> BTreeMap<&str, HashSet<String>> {
        let mut wanted: BTreeMap<&str, HashSet<String>> = BTreeMap::new();
        for item in items {
            if let Some((field, value)) =
                self.lookup_value(item.group_kind(), item.group_metadata())
            {
                wanted.entry(field).or_default().insert(value);
            }
        }
        wanted
    }

    /// 从库里读出查找字段是这些值的组员。`directory` 为空时找整个资源库。
    fn load_members(
        &self,
        connection: &Connection,
        repo_id: &LibraryKey,
        directory: Option<&str>,
        whole: &WholeFolders,
        wanted: &BTreeMap<&str, HashSet<String>>,
    ) -> Result<Vec<Member>, rusqlite::Error> {
        let assets = self.load_group_assets(connection, repo_id, directory, whole, wanted)?;
        Ok(assets
            .into_iter()
            .filter_map(|asset| {
                let seed = self.seed(&asset.path, asset.kind.as_deref(), &asset.metadata)?;
                Some((asset.path, seed))
            })
            .collect())
    }

    /// 查找字段是这些值的素材，带判定好的类型和全部元数据。
    fn load_group_assets(
        &self,
        connection: &Connection,
        repo_id: &LibraryKey,
        directory: Option<&str>,
        whole: &WholeFolders,
        wanted: &BTreeMap<&str, HashSet<String>>,
    ) -> Result<Vec<GroupAsset>, rusqlite::Error> {
        if wanted.is_empty() {
            return Ok(Vec::new());
        }
        // 当成一件的子文件夹在目录里也是一个条目，它的主文件却在下一层，要到整个库里去找。
        let leads = directory.map(|directory| whole.leads_in(directory));
        let leads = leads.filter(|leads| !leads.is_empty());
        let mut candidates = BTreeMap::new();
        for (field, values) in wanted {
            let mut found = load_field_values(connection, repo_id, directory, field)?;
            if let Some(leads) = &leads {
                let library = load_field_values(connection, repo_id, None, field)?;
                let below = library.into_iter();
                found.extend(below.filter(|(_, file, _)| leads.contains(file.path.as_str())));
            } else if directory.is_none() {
                found.retain(|(_, file, _)| !whole.hides(&file.path, ""));
            }
            for (asset_id, file, value) in found {
                if field_text(field, &value)
                    .is_some_and(|text| values.contains(&text.to_lowercase()))
                {
                    candidates.insert(asset_id, file);
                }
            }
        }
        let ids = candidates.keys().cloned().collect::<Vec<_>>();
        let mut metadata_by_asset = load_metadata_maps_for_assets(connection, &ids)?;
        Ok(candidates
            .into_iter()
            .map(|(asset_id, file)| {
                let metadata = metadata_by_asset.remove(&asset_id).unwrap_or_default();
                GroupAsset {
                    folder_name: None,
                    kind: self.resolve(&file.extension, &metadata),
                    asset_id,
                    path: file.path,
                    extension: file.extension,
                    is_virtual: file.is_virtual,
                    size_bytes: file.size_bytes,
                    modified_at: file.modified_at,
                    metadata,
                }
            })
            .collect())
    }
}

/// 按组归好并排好次序，只有一个成员的不算组。`path_of` 取成员的路径，次序字段分不出先后时按它。
fn ordered_groups<T>(members: Vec<(T, Seed)>, path_of: impl Fn(&T) -> &str) -> Vec<Vec<(T, Seed)>> {
    let mut by_key: HashMap<String, Vec<(T, Seed)>> = HashMap::new();
    for member in members {
        by_key.entry(member.1.key.clone()).or_default().push(member);
    }
    by_key
        .into_values()
        .filter(|members| members.len() > 1)
        .map(|mut members| {
            members.sort_by(|(left_item, left), (right_item, right)| {
                compare_order(&left.order, &right.order)
                    .then_with(|| natural_cmp(path_of(left_item), path_of(right_item)))
            });
            members
        })
        .collect()
}

/// 数出每组的总数，写上各成员的次序。
fn number_members(members: Vec<Member>) -> HashMap<String, AssetGroup> {
    let mut groups = HashMap::new();
    for members in ordered_groups(members, |path| path) {
        let count = members.len();
        let unit = group_unit(members.iter().map(|(_, seed)| seed));
        for (index, (path, seed)) in members.into_iter().enumerate() {
            groups.insert(
                path,
                AssetGroup {
                    key: seed.key,
                    label: seed.label,
                    title: seed.title,
                    subtitle: seed.subtitle,
                    count,
                    position: index + 1,
                    unit: unit.clone(),
                    noun: seed.noun,
                    missing: Vec::new(),
                },
            );
        }
    }
    groups
}

/// 连续编号的组在最小和最大编号之间缺哪些号。有成员没有整数编号、或者编号不是同一种时不下结论。
fn missing_numbers<'a>(members: impl Iterator<Item = &'a Seed> + Clone) -> Vec<i64> {
    if group_unit(members.clone()).is_none() {
        return Vec::new();
    }
    let numbers = members
        .map(|seed| seed.number().map(|(number, _)| number))
        .collect::<Option<BTreeSet<_>>>();
    let Some(numbers) = numbers else {
        return Vec::new();
    };
    let mut missing = Vec::new();
    for (left, right) in numbers.iter().zip(numbers.iter().skip(1)) {
        let room = AssetGroup::MAX_MISSING - missing.len();
        missing.extend((left + 1..*right).take(room));
    }
    missing
}

/// 文字和数字取成去掉首尾空白的文字，其他类型不能用来分组。
fn text_of(value: &serde_json::Value) -> Option<String> {
    let text = match value {
        serde_json::Value::String(text) => text.trim().to_string(),
        serde_json::Value::Number(number) => number.to_string(),
        _ => return None,
    };
    (!text.is_empty()).then_some(text)
}

/// 分组看的值：手动合成的组是里面的编号，别的字段是它自己的文字。
fn field_text(field: &str, value: &serde_json::Value) -> Option<String> {
    if field == MANUAL_GROUP_KEY {
        return value.get("id").and_then(text_of);
    }
    text_of(value)
}

/// 值所在的文件。
struct ValuedFile {
    path: String,
    extension: String,
    /// 在线条目。
    is_virtual: bool,
    size_bytes: u64,
    modified_at: String,
}

/// 某个元数据字段的一个值：素材编号、文件和值。
type FieldValue = (String, ValuedFile, serde_json::Value);

/// 某个元数据字段的全部值。给了目录时只看它直属的文件。
fn load_field_values(
    connection: &Connection,
    repo_id: &LibraryKey,
    directory: Option<&str>,
    field: &str,
) -> Result<Vec<FieldValue>, rusqlite::Error> {
    let prefix = directory.map(|directory| match directory {
        "" => String::new(),
        directory => format!("{directory}/"),
    });
    let mut stmt = connection.prepare(
        r#"
        SELECT a.asset_id, a.path, a.extension, m.value_json, a.is_virtual, a.size_bytes,
               a.modified_at
        FROM assets a
        JOIN metadata m ON m.asset_id = a.asset_id AND m.key = ?3
        WHERE a.repo_id = ?1
          AND a.status != 'deleted'
          AND (?2 IS NULL OR (
              substr(a.path, 1, length(?2)) = ?2
              AND instr(substr(a.path, length(?2) + 1), '/') = 0
          ))
        "#,
    )?;
    let rows = stmt.query_map(params![repo_id, prefix, field], |row| {
        let value_json: String = row.get(3)?;
        Ok((
            row.get(0)?,
            ValuedFile {
                path: row.get(1)?,
                extension: row.get(2)?,
                is_virtual: row.get::<_, i64>(4)? != 0,
                size_bytes: row.get::<_, i64>(5)?.try_into().unwrap_or_default(),
                modified_at: row.get(6)?,
            },
            parse_json_column(&value_json)?,
        ))
    })?;
    rows.collect()
}

#[cfg(test)]
mod tests;
