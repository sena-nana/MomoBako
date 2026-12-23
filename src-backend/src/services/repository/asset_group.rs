//! 成组素材：把同一张专辑、同一季番剧的文件标成一组。
//!
//! 规则由类型插件在 `contributes.libraryKind.group` 里声明。组在读取时算，不落库；
//! 每个文件仍是独立素材，所以移动、改元数据和撤销都不需要为组另做一套。

use std::cmp::Ordering;
use std::collections::BTreeSet;

use super::*;

/// `contributes.libraryKind.group`。除 `label` 和 `unit` 外都是元数据字段名。
#[derive(Debug, Deserialize)]
pub(super) struct GroupRule {
    label: String,
    /// 全部相等才算同组；第一个没有值就不成组。
    by: Vec<String>,
    title: String,
    #[serde(default)]
    subtitle: Option<String>,
    #[serde(default)]
    order: Vec<String>,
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

/// 组内排序用的值。数字和 `3/12` 这样的序号按数字比，排在文字前面。
#[derive(Debug, PartialEq)]
enum OrderValue {
    Number(f64),
    Text(String),
}

impl OrderValue {
    fn read(value: &serde_json::Value) -> Option<Self> {
        let text = text_of(value)?;
        let number = text.split('/').next().unwrap_or_default().trim();
        Some(match number.parse::<f64>() {
            Ok(number) if number.is_finite() => Self::Number(number),
            _ => Self::Text(text.to_lowercase()),
        })
    }

    fn compare(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Number(left), Self::Number(right)) => left.total_cmp(right),
            (Self::Number(_), Self::Text(_)) => Ordering::Less,
            (Self::Text(_), Self::Number(_)) => Ordering::Greater,
            (Self::Text(left), Self::Text(right)) => left.cmp(right),
        }
    }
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

impl AssetKinds {
    fn seed(
        &self,
        kind: Option<&str>,
        metadata: &BTreeMap<String, serde_json::Value>,
    ) -> Option<Seed> {
        let kind = self
            .kinds
            .iter()
            .find(|item| Some(item.id.as_str()) == kind)?;
        let rule = kind.group.as_ref()?;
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
            key: serde_json::json!([kind.id, parts]).to_string(),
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
    /// 算法：只取这一页出现过的组。先按各类型的首个分组字段在库里挑出目录直属文件的候选，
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

    /// 这些条目的首个分组字段出现过哪些值，按字段名收集。
    fn group_values<'a, T: Groupable + 'a>(
        &self,
        items: impl Iterator<Item = &'a T>,
    ) -> BTreeMap<&str, HashSet<String>> {
        let mut wanted: BTreeMap<&str, HashSet<String>> = BTreeMap::new();
        for item in items {
            let kind = self
                .kinds
                .iter()
                .find(|kind| Some(kind.id.as_str()) == item.group_kind());
            if let Some(rule) = kind.and_then(|kind| kind.group.as_ref()) {
                if let Some(text) = item.group_metadata().get(&rule.by[0]).and_then(text_of) {
                    wanted
                        .entry(rule.by[0].as_str())
                        .or_default()
                        .insert(text.to_lowercase());
                }
            }
        }
        wanted
    }

    /// 从库里读出首个分组字段是这些值的组员。`directory` 为空时找整个资源库。
    fn load_members(
        &self,
        connection: &Connection,
        repo_id: &str,
        directory: Option<&str>,
        wanted: &BTreeMap<&str, HashSet<String>>,
    ) -> Result<Vec<Member>, rusqlite::Error> {
        if wanted.is_empty() {
            return Ok(Vec::new());
        }
        let mut candidates: BTreeMap<String, (String, String)> = BTreeMap::new();
        for (field, values) in wanted {
            for (asset_id, path, extension, value) in
                load_field_values(connection, repo_id, directory, field)?
            {
                if text_of(&value).is_some_and(|text| values.contains(&text.to_lowercase())) {
                    candidates.insert(asset_id, (path, extension));
                }
            }
        }
        let ids = candidates.keys().cloned().collect::<Vec<_>>();
        let metadata_by_asset = load_metadata_maps_for_assets(connection, &ids)?;
        let empty = BTreeMap::new();
        Ok(candidates
            .into_iter()
            .filter_map(|(asset_id, (path, extension))| {
                let metadata = metadata_by_asset.get(&asset_id).unwrap_or(&empty);
                let kind = self.resolve(&extension, metadata);
                Some((path, self.seed(kind.as_deref(), metadata)?))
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
            compare_order(&left.order, &right.order).then_with(|| left_path.cmp(right_path))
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

/// 连续编号的组在最小和最大编号之间缺哪些号。有成员没有整数编号时不下结论。
fn missing_numbers(members: &[Seed]) -> Vec<i64> {
    let numbers = members
        .iter()
        .map(|seed| match seed.order.first() {
            Some(Some(OrderValue::Number(number)))
                if seed.unit.is_some() && number.fract() == 0.0 && number.abs() < 1e9 =>
            {
                Some(*number as i64)
            }
            _ => None,
        })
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

/// 某个元数据字段的值：素材编号、路径、扩展名、值。给了目录时只看它直属的文件。
fn load_field_values(
    connection: &Connection,
    repo_id: &str,
    directory: Option<&str>,
    field: &str,
) -> Result<Vec<(String, String, String, serde_json::Value)>, rusqlite::Error> {
    let prefix = directory.map(|directory| match directory {
        "" => String::new(),
        directory => format!("{directory}/"),
    });
    let mut stmt = connection.prepare(
        r#"
        SELECT a.asset_id, a.path, a.extension, m.value_json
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
