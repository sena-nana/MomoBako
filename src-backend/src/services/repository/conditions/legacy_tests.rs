//! 旧筛选转成什么样，以及父子之间什么时候还能继承。
//!
//! 换掉旧规则以前，新旧两套用随机组合对照过（见提交记录里的「新旧对照」），列出的东西一致；
//! 旧规则删掉以后，这里只固定转换的结果。

use super::legacy::*;
use super::*;
use serde_json::{json, Value};

fn leaf(field: &str, op: &str, value: Value) -> Value {
    json!({ "field": field, "op": op, "value": value })
}

fn filter(value: Value) -> Result<LegacyFilter, Value> {
    LegacyFilter::read(&value.to_string())
}

#[test]
fn every_old_condition_has_its_place() {
    let old = json!({
        "query": "海报\n夏日", "pathPrefix": "a/", "tags": ["red", "blue"], "formats": ["PNG"],
        "assetKinds": ["image"], "colors": ["#b04048", "暖色"], "shapes": ["横图"],
        "metadataFilters": [{ "key": "artist", "value": "林" }, { "key": "artist", "value": "海" }],
        "numberFilters": [{ "key": "width", "min": 100, "max": null }],
        "dateFilters": [{ "key": "shotAt", "from": "2026-01-01", "to": "2026-02-01" }],
        "minRating": 3, "facetFilters": [{ "key": "extension", "values": ["png"] }],
        "excludeQuery": "草稿", "excludeTags": ["旧"], "excludePathPrefixes": ["b"],
        "sort": { "field": "FileName", "direction": "DESC" }, "limit": 0
    });
    let query = convert_filter(&filter(old).unwrap());
    assert_eq!(
        serde_json::to_value(&query.condition).unwrap(),
        json!({ "all": [
            leaf("asset.folder", "within", json!("a")),
            leaf("asset.text", "contains", json!("海报")),
            leaf("asset.text", "contains", json!("夏日")),
            leaf("asset.extension", "is", json!(["PNG"])),
            leaf("asset.kind", "is", json!(["image"])),
            leaf("tags", "contains", json!("red")),
            leaf("tags", "contains", json!("blue")),
            leaf("artist", "contains", json!(["林", "海"])),
            { "any": [
                leaf("media.color", "near", json!(["#b04048"])),
                leaf("color", "contains", json!(["暖色"])),
            ] },
            { "any": [
                leaf("media.shape", "is", json!(["landscape"])),
                leaf("shape", "contains", json!(["横图"])),
            ] },
            leaf("width", "gte", json!(100.0)),
            leaf("shotAt", "between", json!(["2026-01-01", "2026-02-01"])),
            leaf("rating", "gte", json!(3.0)),
            leaf("asset.extension", "is", json!(["png"])),
            { "none": [
                leaf("asset.text", "contains", json!("草稿")),
                leaf("asset.folder", "within", json!("b")),
                leaf("tags", "contains", json!("旧")),
            ] },
        ] })
    );
    assert_eq!(query.sort[0].field, "name");
    assert_eq!(query.sort[0].direction, "desc");
    assert_eq!(query.limit, None);
}

#[test]
fn any_mode_covers_the_folder_but_not_exclusions() {
    let old = json!({
        "matchMode": "or", "pathPrefix": "a", "tags": ["red", "blue"], "excludeTags": ["旧"]
    });
    assert_eq!(
        serde_json::to_value(convert_filter(&filter(old).unwrap()).condition).unwrap(),
        json!({ "all": [
            { "any": [
                leaf("asset.folder", "within", json!("a")),
                { "all": [leaf("tags", "contains", json!("red")), leaf("tags", "contains", json!("blue"))] },
            ] },
            { "none": [leaf("tags", "contains", json!("旧"))] },
        ] })
    );
}

/// 两种规则结果一样的继续继承；不一样的写上完整条件，不再继承。
#[test]
fn children_keep_inheriting_only_when_nothing_changes() {
    let convert = |parent: Value, child: Value| {
        let folder = |id: &str, parent: Option<&str>, value: Value| LegacyFolder {
            id: id.into(),
            parent_id: parent.map(str::to_string),
            filter: filter(value),
        };
        convert_folders(&[folder("p", None, parent), folder("c", Some("p"), child)]).remove(1)
    };
    for (parent, child) in [
        (
            json!({ "tags": ["red"] }),
            json!({ "tags": ["blue"], "minRating": 3 }),
        ),
        (
            json!({ "pathPrefix": "a", "minRating": 2 }),
            json!({ "pathPrefix": "a/b", "minRating": 4 }),
        ),
        (
            json!({ "excludeTags": ["旧"] }),
            json!({ "excludeTags": ["草稿"] }),
        ),
        (
            json!({ "assetKinds": ["image", "video"] }),
            json!({ "assetKinds": ["image"] }),
        ),
    ] {
        let converted = convert(parent, child.clone());
        assert!(converted.inherits && !converted.detached, "{child}");
    }
    for (parent, child) in [
        // 以前同一个字段是「或」，父子的格式合起来变宽了。
        (json!({ "formats": ["png"] }), json!({ "formats": ["jpg"] })),
        // 以前子级的匹配方式管着父级的条件。
        (
            json!({ "tags": ["red"] }),
            json!({ "matchMode": "or", "formats": ["jpg"], "minRating": 3 }),
        ),
        (
            json!({ "metadataFilters": [{ "key": "a", "value": "1" }] }),
            json!({ "metadataFilters": [{ "key": "a", "value": "2" }] }),
        ),
    ] {
        let converted = convert(parent, child.clone());
        assert!(!converted.inherits && converted.detached, "{child}");
    }
    // 读不出来的什么也不列，原文留着。
    let broken = convert(json!({}), json!({ "tags": 3 }));
    assert_eq!(
        broken.query.condition,
        Condition::all([Condition::Unread(json!({ "tags": 3 }))])
    );
    // 上一级读不出来时照样继承，跟着什么也不列，不会反而变多。
    let below = convert(json!({ "tags": 3 }), json!({ "formats": ["jpg"] }));
    assert!(below.inherits && !below.detached);
    // 指不出文件夹的排除不算条件。
    let root = convert(json!({}), json!({ "excludePathPrefixes": ["/", "."] }));
    assert!(root.query.condition.is_empty());
}

/// 来源里存着旧写法的智能文件夹，读的时候转换；新写法原样读。
#[test]
fn stored_folders_are_read_in_either_form() {
    let common =
        json!({ "repoId": "r", "name": "n", "sortOrder": 0, "createdAt": "", "updatedAt": "" });
    let with = |extra: Value| {
        let mut item = common.as_object().unwrap().clone();
        item.extend(extra.as_object().unwrap().clone());
        Value::Object(item)
    };
    let items = json!([
        with(json!({ "smartFolderId": "a", "parentId": null, "filter": { "formats": ["png"] } })),
        with(json!({ "smartFolderId": "b", "parentId": "a", "filter": { "formats": ["jpg"] } })),
        with(
            json!({ "smartFolderId": "c", "parentId": "a", "query": { "version": 2 }, "inherits": false })
        ),
    ]);
    let folders = read_smart_folders(items).unwrap();
    let state = folders
        .iter()
        .map(|folder| (folder.inherits, folder.detached_by_upgrade))
        .collect::<Vec<_>>();
    assert_eq!(state, [(true, false), (false, true), (false, false)]);
    assert_eq!(
        folders[1].query.condition,
        Condition::all([Condition::field(
            "asset.extension",
            "is",
            vec!["png", "jpg"]
        )])
    );
}
