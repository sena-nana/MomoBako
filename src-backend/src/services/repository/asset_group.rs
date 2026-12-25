//! 成组素材：把同一张专辑、同一季番剧的文件标成一组。
//!
//! 规则由类型插件在 `contributes.libraryKind.group` 里声明。组在读取时算，不落库；
//! 每个文件仍是独立素材，所以移动、改元数据和撤销都不需要为组另做一套。
//! 用户手动合成的组写在元数据 `manualGroup` 里，不限类型，优先于插件的规则。

use std::cmp::Ordering;
use std::collections::BTreeSet;

use super::progress::load_shown_progress;
use super::*;

/// 手动合成的组：`{ id, title }`，编号相同就是同组。
pub(super) const MANUAL_GROUP_KEY: &str = "manualGroup";
/// 手动合成的组的叫法。
const MANUAL_GROUP_LABEL: &str = "组";

/// 算好的一次手动组改动：写给每个素材的值，空是离开现在的组。
pub(super) struct ManualGroupWrite {
    value: serde_json::Value,
    /// 同组的都走了、只剩自己的素材：一起离开，不留下看不见又拆不掉的组。
    alone: HashSet<String>,
}

impl ManualGroupWrite {
    /// 查清楚要改哪些素材、写什么。给了 `id` 时把它在整个资源库里的成员都加进 `asset_ids`。
    pub(super) fn resolve(
        connection: &Connection,
        repo_id: &str,
        change: ManualGroupChange,
        asset_ids: &mut Vec<String>,
    ) -> Result<Self, String> {
        let title = match change.title.as_deref().map(str::trim) {
            Some("") => return Err("组名不能为空".to_string()),
            title => title.map(str::to_string),
        };
        let mut groups: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (asset_id, _, _, value, _) in
            load_field_values(connection, repo_id, None, MANUAL_GROUP_KEY).map_err(db_error)?
        {
            if let Some(id) = field_text(MANUAL_GROUP_KEY, &value) {
                groups.entry(id).or_default().push(asset_id);
            }
        }
        if let Some(id) = &change.id {
            let members = groups
                .remove(id)
                .ok_or_else(|| format!("manual group not found: {id}"))?;
            asset_ids.extend(members);
        }
        // 写一个多归属成员会连着写它的全部别名，所以都按文件数，别名算同一个。
        let aliases = load_alias_groups(connection, repo_id).map_err(db_error)?;
        let file = |asset_id: &String| aliases.get(asset_id).unwrap_or(asset_id).clone();
        let moved = asset_ids.iter().map(file).collect::<HashSet<_>>();
        let mut alone = HashSet::new();
        for members in groups.into_values() {
            let leaving = members
                .iter()
                .any(|asset_id| moved.contains(&file(asset_id)));
            let mut left = members
                .into_iter()
                .map(|asset_id| (file(&asset_id), asset_id))
                .filter(|(file, _)| !moved.contains(file))
                .collect::<BTreeMap<_, _>>();
            if leaving && left.len() == 1 {
                alone.extend(left.pop_first().map(|(_, asset_id)| asset_id));
            }
        }
        let Some(title) = title else {
            asset_ids.extend(alone.iter().cloned());
            return Ok(Self {
                value: serde_json::Value::Null,
                alone,
            });
        };
        let id = match change.id {
            Some(id) => id,
            None if moved.len() < 2 => {
                return Err("至少要两个文件才能合成一组".to_string());
            }
            None => new_group_id()?,
        };
        asset_ids.extend(alone.iter().cloned());
        Ok(Self {
            value: serde_json::json!({ "id": id, "title": title }),
            alone,
        })
    }

    /// 和现状一样时没有要写的。
    pub(super) fn patch(
        &self,
        asset_id: &str,
        current: &BTreeMap<String, serde_json::Value>,
    ) -> Option<(String, serde_json::Value)> {
        let value = if self.alone.contains(asset_id) {
            &serde_json::Value::Null
        } else {
            &self.value
        };
        let now = current
            .get(MANUAL_GROUP_KEY)
            .unwrap_or(&serde_json::Value::Null);
        (now != value).then(|| (MANUAL_GROUP_KEY.to_string(), value.clone()))
    }
}

/// 新组的编号：16 个随机字节。
fn new_group_id() -> Result<String, String> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).map_err(|error| format!("组的编号没有生成：{error}"))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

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
    /// 写了量词，就是说第一个排序字段给成员连续编号。
    #[serde(default)]
    unit: Option<String>,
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
    unit: Option<String>,
}

/// 组内排序用的值。数字和 `3/12` 这样的序号按数字比，排在文字前面；文字按自然序比。
#[derive(Debug, PartialEq)]
enum OrderValue {
    Number(f64),
    Text(String),
}

impl OrderValue {
    fn read(value: &serde_json::Value) -> Option<Self> {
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
fn natural_cmp(left: &str, right: &str) -> Ordering {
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

/// 开头连着的一段数字或一段非数字，和剩下的部分。
fn split_segment(text: &str) -> (&str, &str) {
    let digits = text.starts_with(|character: char| character.is_ascii_digit());
    let end = text
        .find(|character: char| character.is_ascii_digit() != digits)
        .unwrap_or(text.len());
    text.split_at(end)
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
groupable!(SearchHit);

/// 组的一个成员：路径和它的组内信息。
type Member = (String, Seed);

/// 从库里读出的一个候选组员。
struct GroupAsset {
    asset_id: String,
    path: String,
    extension: String,
    is_virtual: bool,
    kind: Option<String>,
    metadata: BTreeMap<String, serde_json::Value>,
}

impl GroupAsset {
    fn into_member(
        self,
        rule: Option<&GroupRule>,
        number: Option<i64>,
        progress: &mut HashMap<String, AssetProgress>,
    ) -> AssetGroupMember {
        let filename = self.path.rsplit('/').next().unwrap_or_default();
        let stem = filename.rsplit_once('.').map_or(filename, |(stem, _)| stem);
        let title = rule
            .and_then(|rule| rule.member_title.as_ref())
            .and_then(|field| self.metadata.get(field))
            .and_then(text_of)
            // 扫描时种下的标题就是文件名，不当成用户写的。
            .filter(|title| title != filename)
            .unwrap_or_else(|| stem.to_string());
        let duration_ms = ["durationMs", "trackDurationMs"]
            .iter()
            .filter_map(|key| self.metadata.get(*key))
            .find_map(positive_ms);
        let progress = progress.remove(&self.asset_id);
        AssetGroupMember {
            title,
            number,
            duration_ms: duration_ms
                .or_else(|| progress.as_ref().and_then(|progress| progress.duration_ms)),
            progress,
            // 由 `query::list_group_members` 补上。
            thumbnail_path: None,
            asset_id: self.asset_id,
            path: self.path,
            extension: self.extension,
            is_virtual: self.is_virtual,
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
        kind: Option<&str>,
        metadata: &BTreeMap<String, serde_json::Value>,
    ) -> Option<Seed> {
        let manual = metadata
            .get(MANUAL_GROUP_KEY)
            .and_then(|group| Some((group, field_text(MANUAL_GROUP_KEY, group)?)));
        if let Some((group, id)) = manual {
            return Some(Seed {
                key: serde_json::json!(["manual", id]).to_string(),
                label: MANUAL_GROUP_LABEL.to_string(),
                title: group.get("title").and_then(text_of).unwrap_or_default(),
                subtitle: None,
                order: Vec::new(),
                unit: None,
            });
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
        Some(Seed {
            key: serde_json::json!([kind, parts]).to_string(),
            label: rule.label.clone(),
            title: value(&rule.title).unwrap_or(first),
            subtitle: rule.subtitle.as_ref().and_then(value),
            order: rule
                .order
                .iter()
                .map(|field| metadata.get(field).and_then(OrderValue::read))
                .collect(),
            unit: rule.unit.clone(),
        })
    }

    /// 给整个范围都在手里的条目写上所属的组。要在截断之前调用，总数才对。
    pub(super) fn attach_groups<T: Groupable>(&self, items: &mut [T]) {
        let members = items
            .iter()
            .filter_map(|item| {
                let seed = self.seed(item.group_kind(), item.group_metadata())?;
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
        repo_id: &str,
        directory: &str,
        entries: &mut [FileBrowserEntry],
    ) -> Result<(), rusqlite::Error> {
        let wanted = self.group_values(entries.iter());
        let members = self.load_members(connection, repo_id, Some(directory), &wanted)?;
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
        repo_id: &str,
        items: &mut [T],
    ) -> Result<(), rusqlite::Error> {
        let numbered = items.iter_mut().filter_map(|item| {
            let numbered = item.group_mut().as_ref()?.unit.is_some();
            numbered.then_some(&*item)
        });
        let wanted = self.group_values(numbered);
        let members = self.load_members(connection, repo_id, None, &wanted)?;
        let mut by_key: HashMap<String, Vec<Seed>> = HashMap::new();
        for (_, seed) in members {
            by_key.entry(seed.key.clone()).or_default().push(seed);
        }
        let gaps = by_key
            .into_iter()
            .map(|(key, seeds)| (key, missing_numbers(&seeds)))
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
        repo_id: &str,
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
        let Some(own) = self.seed(kind.as_deref(), &metadata) else {
            return Ok(None);
        };
        let wanted = self
            .lookup_value(kind.as_deref(), &metadata)
            .map(|(field, value)| (field, HashSet::from([value])))
            .into_iter()
            .collect::<BTreeMap<_, _>>();
        let mut found = self
            .load_group_assets(connection, repo_id, None, &wanted)?
            .into_iter()
            .filter_map(|asset| {
                let seed = self.seed(asset.kind.as_deref(), &asset.metadata)?;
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
        let (seeds, assets): (Vec<_>, Vec<_>) = found.into_iter().unzip();
        let group = AssetGroup {
            key: own.key,
            label: own.label,
            title: own.title,
            subtitle: own.subtitle,
            count: seeds.len(),
            position,
            unit: own.unit,
            missing: missing_numbers(&seeds),
        };
        let members = seeds
            .iter()
            .zip(assets)
            .map(|(seed, asset)| {
                let rule = self.rule(asset.kind.as_deref());
                asset.into_member(rule, whole_number(seed), &mut progress)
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
        repo_id: &str,
        directory: Option<&str>,
        wanted: &BTreeMap<&str, HashSet<String>>,
    ) -> Result<Vec<Member>, rusqlite::Error> {
        let assets = self.load_group_assets(connection, repo_id, directory, wanted)?;
        Ok(assets
            .into_iter()
            .filter_map(|asset| {
                let seed = self.seed(asset.kind.as_deref(), &asset.metadata)?;
                Some((asset.path, seed))
            })
            .collect())
    }

    /// 查找字段是这些值的素材，带判定好的类型和全部元数据。
    fn load_group_assets(
        &self,
        connection: &Connection,
        repo_id: &str,
        directory: Option<&str>,
        wanted: &BTreeMap<&str, HashSet<String>>,
    ) -> Result<Vec<GroupAsset>, rusqlite::Error> {
        if wanted.is_empty() {
            return Ok(Vec::new());
        }
        let mut candidates: BTreeMap<String, (String, String, bool)> = BTreeMap::new();
        for (field, values) in wanted {
            for (asset_id, path, extension, value, is_virtual) in
                load_field_values(connection, repo_id, directory, field)?
            {
                if field_text(field, &value)
                    .is_some_and(|text| values.contains(&text.to_lowercase()))
                {
                    candidates.insert(asset_id, (path, extension, is_virtual));
                }
            }
        }
        let ids = candidates.keys().cloned().collect::<Vec<_>>();
        let mut metadata_by_asset = load_metadata_maps_for_assets(connection, &ids)?;
        Ok(candidates
            .into_iter()
            .map(|(asset_id, (path, extension, is_virtual))| {
                let metadata = metadata_by_asset.remove(&asset_id).unwrap_or_default();
                GroupAsset {
                    kind: self.resolve(&extension, &metadata),
                    asset_id,
                    path,
                    extension,
                    is_virtual,
                    metadata,
                }
            })
            .collect())
    }
}

/// 数出每组的总数并排好次序。只有一个成员的不算组。
fn number_members(members: Vec<Member>) -> HashMap<String, AssetGroup> {
    let mut by_key: BTreeMap<String, Vec<Member>> = BTreeMap::new();
    for member in members {
        by_key.entry(member.1.key.clone()).or_default().push(member);
    }
    let mut groups = HashMap::new();
    for mut members in by_key.into_values().filter(|members| members.len() > 1) {
        members.sort_by(|(left_path, left), (right_path, right)| {
            compare_order(&left.order, &right.order)
                .then_with(|| natural_cmp(left_path, right_path))
        });
        let count = members.len();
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
                    unit: seed.unit,
                    missing: Vec::new(),
                },
            );
        }
    }
    groups
}

/// 连续编号的组里这个成员的编号，不是整数时没有。
fn whole_number(seed: &Seed) -> Option<i64> {
    match seed.order.first() {
        Some(Some(OrderValue::Number(number)))
            if seed.unit.is_some() && number.fract() == 0.0 && number.abs() < 1e9 =>
        {
            Some(*number as i64)
        }
        _ => None,
    }
}

/// 连续编号的组在最小和最大编号之间缺哪些号。有成员没有整数编号时不下结论。
fn missing_numbers(members: &[Seed]) -> Vec<i64> {
    let numbers = members
        .iter()
        .map(whole_number)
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

/// 逐个字段比，没有值的排在后面。
fn compare_order(left: &[Option<OrderValue>], right: &[Option<OrderValue>]) -> Ordering {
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

/// 多归属成员各自的别名组编号，没有别名的不在里面。
fn load_alias_groups(
    connection: &Connection,
    repo_id: &str,
) -> Result<HashMap<String, String>, rusqlite::Error> {
    let mut stmt = connection
        .prepare("SELECT asset_id, alias_group_id FROM asset_alias_members WHERE repo_id = ?1")?;
    let rows = stmt.query_map(params![repo_id], |row| Ok((row.get(0)?, row.get(1)?)))?;
    rows.collect()
}

/// 某个元数据字段的一个值：素材编号、路径、扩展名、值、是不是在线条目。
type FieldValue = (String, String, String, serde_json::Value, bool);

/// 某个元数据字段的全部值。给了目录时只看它直属的文件。
fn load_field_values(
    connection: &Connection,
    repo_id: &str,
    directory: Option<&str>,
    field: &str,
) -> Result<Vec<FieldValue>, rusqlite::Error> {
    let prefix = directory.map(|directory| match directory {
        "" => String::new(),
        directory => format!("{directory}/"),
    });
    let mut stmt = connection.prepare(
        r#"
        SELECT a.asset_id, a.path, a.extension, m.value_json, a.is_virtual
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
            row.get(1)?,
            row.get(2)?,
            parse_json_column(&value_json)?,
            row.get::<_, i64>(4)? != 0,
        ))
    })?;
    rows.collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct Item {
        path: String,
        kind: Option<String>,
        metadata: BTreeMap<String, serde_json::Value>,
        group: Option<AssetGroup>,
    }

    impl Groupable for Item {
        fn group_path(&self) -> &str {
            &self.path
        }
        fn group_kind(&self) -> Option<&str> {
            self.kind.as_deref()
        }
        fn group_metadata(&self) -> &BTreeMap<String, serde_json::Value> {
            &self.metadata
        }
        fn group_mut(&mut self) -> &mut Option<AssetGroup> {
            &mut self.group
        }
    }

    fn item(path: &str, kind: &str, metadata: serde_json::Value) -> Item {
        Item {
            path: path.to_string(),
            kind: Some(kind.to_string()),
            metadata: serde_json::from_value(metadata).unwrap(),
            group: None,
        }
    }

    fn grouped(mut items: Vec<Item>) -> Vec<Option<(String, usize, usize)>> {
        let audio = json!({ "id": "audio", "group": {
            "label": "专辑", "by": ["album", "albumArtist"], "title": "album",
            "subtitle": "albumArtist", "order": ["discNumber", "trackNumber"]
        } });
        let broken = json!({ "id": "video", "group": { "label": "x", "by": [], "title": "y" } });
        let kinds = AssetKinds::declared_by([("audio", &audio), ("video", &broken)].into_iter());
        kinds.attach_groups(&mut items);
        items
            .into_iter()
            .map(|item| {
                item.group
                    .map(|group| (group.title, group.count, group.position))
            })
            .collect()
    }

    #[test]
    fn members_are_numbered_by_the_declared_order() {
        let result = grouped(vec![
            item(
                "a.mp3",
                "audio",
                json!({ "album": "Night", "trackNumber": "10/12" }),
            ),
            item(
                "b.mp3",
                "audio",
                json!({ "album": " night ", "trackNumber": 2 }),
            ),
            item("c.mp3", "audio", json!({ "album": "Night" })),
        ]);
        assert_eq!(result[0], Some(("Night".to_string(), 3, 2)));
        assert_eq!(result[1].as_ref().unwrap().2, 1);
        assert_eq!(result[2].as_ref().unwrap().2, 3, "没有序号的排最后");
    }

    #[test]
    fn a_numbered_group_reports_the_gaps() {
        let missing = |unit: Option<&str>, numbers: &[serde_json::Value]| {
            let kind = json!({ "id": "anime", "group": {
                "label": "系列", "by": ["title"], "title": "title",
                "order": ["episodeNumber"], "unit": unit
            } });
            let kinds = AssetKinds::declared_by([("anime", &kind)].into_iter());
            let seeds = numbers
                .iter()
                .map(|number| {
                    let metadata = json!({ "title": "A", "episodeNumber": number });
                    let metadata = serde_json::from_value(metadata).unwrap();
                    kinds.seed(Some("anime"), &metadata).expect("成组")
                })
                .collect::<Vec<_>>();
            missing_numbers(&seeds)
        };
        assert_eq!(
            missing(Some("集"), &[json!(6), json!(3), json!("4")]),
            [5],
            "从最小的编号算起"
        );
        assert_eq!(
            missing(Some("集"), &[json!(1), json!(1), json!(2)]),
            Vec::<i64>::new()
        );
        assert_eq!(
            missing(None, &[json!(1), json!(5)]),
            Vec::<i64>::new(),
            "没声明连续编号"
        );
        assert_eq!(
            missing(Some("集"), &[json!(1), json!(5), json!("OVA")]),
            Vec::<i64>::new()
        );
        assert_eq!(missing(Some("集"), &[json!(0), json!(9_000)]).len(), 100);
    }

    #[test]
    fn members_are_looked_up_by_the_title() {
        let video = json!({ "id": "video", "group": {
            "label": "系列", "by": ["seasonNumber", "title"], "title": "title",
        } });
        let kinds = AssetKinds::declared_by([("video", &video)].into_iter());
        let lookup = |metadata: serde_json::Value| {
            let metadata = serde_json::from_value(metadata).expect("元数据");
            kinds
                .lookup_value(Some("video"), &metadata)
                .map(|(field, value)| (field.to_string(), value))
        };
        let of = |field: &str, value: &str| Some((field.to_string(), value.to_string()));
        assert_eq!(
            lookup(json!({ "seasonNumber": 1, "title": "Harbor" })),
            of("title", "harbor")
        );
        assert_eq!(
            lookup(json!({ "seasonNumber": 1 })),
            of("seasonNumber", "1")
        );
        assert_eq!(lookup(json!({ "title": "Harbor" })), None, "电影不成组");
    }

    #[test]
    fn unrelated_assets_are_left_alone() {
        let result = grouped(vec![
            item(
                "a.mp3",
                "audio",
                json!({ "album": "Night", "albumArtist": "A" }),
            ),
            item(
                "b.mp3",
                "audio",
                json!({ "album": "Night", "albumArtist": "B" }),
            ),
            item("c.mp3", "audio", json!({ "albumArtist": "A" })),
            item(
                "d.mkv",
                "video",
                json!({ "album": "Night", "albumArtist": "A" }),
            ),
        ]);
        assert_eq!(
            result,
            [None, None, None, None],
            "只有一个成员或别的类型都不成组"
        );
    }
}
