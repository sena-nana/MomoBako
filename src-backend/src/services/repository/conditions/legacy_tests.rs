//! 新旧对照：同一批素材、同一批条件，两套规则列出来的要一样。

use super::legacy::*;
use super::*;
use serde_json::{json, Value};

/// 固定种子的伪随机数，失败时能重现。
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.0 >> 33) as usize) % sides
    }

    fn pick(&mut self, items: &[Value]) -> Value {
        items[self.roll(items.len())].clone()
    }

    fn some(&mut self, items: &[Value]) -> Vec<Value> {
        (0..=self.roll(2)).map(|_| self.pick(items)).collect()
    }
}

struct Item {
    asset: AssetSummary,
    metadata: BTreeMap<String, Value>,
    kind: Option<String>,
}

fn items(dice: &mut Dice) -> Vec<Item> {
    (0..160)
        .map(|index| {
            let folder = ["", "a/", "a/b/", "ab/", "c/"][dice.roll(5)];
            let extension = ["png", "JPG", "mp3", "psd"][dice.roll(4)];
            let filename = format!(
                "{} {index}.{extension}",
                ["Red cat", "sea", "夏日"][dice.roll(3)]
            );
            let mut asset = tests::asset();
            asset.path = format!("{folder}{filename}");
            asset.filename = filename;
            asset.extension = extension.to_string();
            asset.tags = dice
                .some(&["Red", "reddish", "草图", "Final"].map(Value::from))
                .iter()
                .map(|tag| tag.as_str().unwrap().to_string())
                .collect();
            let mut metadata = BTreeMap::new();
            for (key, values) in [
                ("rating", vec![json!(1), json!(3), json!(5)]),
                (
                    "artist",
                    vec![json!("林间"), json!(["海风", "林间"]), json!("Sea")],
                ),
                (
                    "color",
                    vec![json!("红色"), json!("#b3434a"), json!("#336699")],
                ),
                (
                    "thumbnailPalette",
                    vec![json!(["#101010", "#b3434a"]), json!(["#40b048"])],
                ),
                ("width", vec![json!(100), json!(2000)]),
                (
                    "shotAt",
                    vec![json!("2025-03-01T00:00:00Z"), json!("2026-07-01T09:00:00Z")],
                ),
            ] {
                if dice.roll(3) > 0 {
                    metadata.insert(key.to_string(), dice.pick(&values));
                }
            }
            let kind = ["image", "audio"]
                .get(dice.roll(3))
                .map(ToString::to_string);
            Item {
                asset,
                metadata,
                kind,
            }
        })
        .collect()
}

/// 随便组合几个旧条件。
fn filter(dice: &mut Dice) -> Value {
    let hex = [
        json!("#b04048"),
        json!("#336699"),
        json!("红色"),
        json!("蓝"),
        json!("暖"),
    ];
    let keyed = |dice: &mut Dice| {
        if dice.roll(2) == 0 {
            json!({ "key": "artist", "value": dice.pick(&["林", "sea", "海风"].map(Value::from)) })
        } else {
            json!({ "key": "color", "value": dice.pick(&hex) })
        }
    };
    let number = |dice: &mut Dice| json!([{ "key": "width", "min": dice.pick(&[json!(null), json!(500)]), "max": 1000 }]);
    let date = || json!([{ "key": "shotAt", "from": "2026-01-01T00:00:00Z", "to": null }]);
    let mut filter = serde_json::Map::new();
    let formats = ["png", "jpg", "mp3"].map(Value::from);
    let tags = ["red", "草", "Final"].map(Value::from);
    let kinds = ["image", "Audio", "video"].map(Value::from);
    let folders = ["a", "a/b", "c"].map(Value::from);
    for _ in 0..=dice.roll(3) {
        let (key, value) = match dice.roll(20) {
            0 => (
                "query",
                dice.pick(&[
                    json!("red"),
                    json!("sea\n1"),
                    json!("artist"),
                    json!("夏日 1"),
                ]),
            ),
            1 => ("pathPrefix", dice.pick(&folders)),
            2 => ("excludeQuery", dice.pick(&[json!("sea"), json!("cat\n3")])),
            3 => ("excludePathPrefixes", json!(dice.some(&folders))),
            4 => ("tags", json!(dice.some(&tags))),
            5 => ("formats", json!(dice.some(&formats))),
            6 => ("assetKinds", json!(dice.some(&kinds))),
            7 => ("colors", json!(dice.some(&hex))),
            8 => ("metadataFilters", json!([keyed(dice), keyed(dice)])),
            9 => ("excludeTags", json!(dice.some(&tags))),
            10 => ("excludeFormats", json!(dice.some(&formats))),
            11 => ("excludeAssetKinds", json!(dice.some(&kinds))),
            12 => ("excludeMetadataFilters", json!([keyed(dice), keyed(dice)])),
            13 => ("excludeNumberFilters", number(dice)),
            14 => ("excludeDateFilters", date()),
            15 => ("numberFilters", number(dice)),
            16 => ("dateFilters", date()),
            17 => ("minRating", dice.pick(&[json!(0), json!(2), json!(4)])),
            18 => (
                "facetFilters",
                dice.pick(&[
                    json!([{ "key": "artist", "values": ["林间"] }]),
                    json!([{ "key": "extension", "values": ["PNG"] }]),
                    json!([{ "key": "shotAt:year", "values": ["2026"] }]),
                ]),
            ),
            _ => ("matchMode", dice.pick(&[json!("or"), json!("and")])),
        };
        filter.insert(key.to_string(), value);
    }
    if dice.roll(3) == 0 {
        filter.insert("matchMode".into(), json!("or"));
    }
    Value::Object(filter)
}

fn repo() -> RepositorySummary {
    serde_json::from_value(json!({
        "repoId": "r", "name": "库", "path": "", "status": "", "assetCount": 0, "updatedAt": "",
        "backend": { "pluginId": "p", "kind": "local", "name": "", "capabilities": [] }
    }))
    .expect("资源库")
}

fn new_rules(items: &[Item], condition: &Condition) -> Vec<String> {
    items
        .iter()
        .filter(|item| {
            let subject = Subject {
                repo_name: "库",
                asset: &item.asset,
                metadata: &item.metadata,
                kind: item.kind.as_deref(),
                progress: None,
                dimensions: ("width", "height"),
            };
            evaluate(condition, &subject) == Verdict::Yes
        })
        .map(|item| item.asset.path.clone())
        .collect()
}

fn old_rules(items: &[Item], filter: &SmartFolderFilter) -> Vec<String> {
    items
        .iter()
        .filter(|item| {
            smart_folder_filter_matches(
                &repo(),
                &item.asset,
                &item.metadata,
                item.kind.as_deref(),
                filter,
            )
        })
        .map(|item| item.asset.path.clone())
        .collect()
}

#[test]
fn converted_filters_list_the_same_files() {
    let mut dice = Dice(7);
    let items = items(&mut dice);
    let mut found = 0;
    for _ in 0..1200 {
        let raw = filter(&mut dice);
        let old = normalize_smart_folder_filter(serde_json::from_value(raw.clone()).unwrap());
        let new = convert_filter(&serde_json::from_value(raw.clone()).unwrap());
        let listed = old_rules(&items, &old);
        found += usize::from(!listed.is_empty() && listed.len() < items.len());
        assert_eq!(new_rules(&items, &new.condition), listed, "{raw}\n{new:?}");
    }
    assert!(found > 400, "大多数条件要有得选：{found}");
}

#[test]
fn converted_trees_list_the_same_files() {
    let mut dice = Dice(11);
    let items = items(&mut dice);
    let (mut inheriting, mut standing) = (0, 0);
    for _ in 0..500 {
        let raw = [filter(&mut dice), filter(&mut dice), filter(&mut dice)];
        let parents = [None, Some("0".to_string()), Some("1".to_string())];
        let folder = |index: usize| SmartFolder {
            smart_folder_id: index.to_string(),
            repo_id: "r".into(),
            parent_id: parents[index].clone(),
            name: String::new(),
            filter: serde_json::from_value(raw[index].clone()).unwrap(),
            sort_order: 0,
            created_at: String::new(),
            updated_at: String::new(),
        };
        let old = [folder(0), folder(1), folder(2)];
        let new = convert_folders(&[0, 1, 2].map(|index| LegacyFolder {
            id: index.to_string(),
            parent_id: parents[index].clone(),
            filter: serde_json::from_value(raw[index].clone()).unwrap(),
        }));
        let mut effective = Condition::default();
        for (index, (query, inherits)) in new.iter().enumerate() {
            effective = if *inherits {
                inheriting += 1;
                effective.and(query.condition.clone())
            } else {
                standing += usize::from(index > 0);
                query.condition.clone()
            };
            assert_eq!(
                new_rules(&items, &effective),
                old_rules(&items, &inherited_smart_folder_filter(&old, &old[index])),
                "{index} {raw:?}\n{new:?}"
            );
        }
    }
    assert!(
        inheriting > 100 && standing > 100,
        "{inheriting} {standing}"
    );
}
