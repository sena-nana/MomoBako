//! 三种结果怎么往上传、各种比较，以及搜索框的写法。

use super::*;
use serde_json::json;

fn tree(value: serde_json::Value) -> Condition {
    serde_json::from_value(value).expect("条件")
}

pub(super) fn asset() -> AssetSummary {
    AssetSummary {
        asset_id: "a".into(),
        repo_id: "r".into(),
        path: "海报/夏日 企划.PNG".into(),
        filename: "夏日 企划.PNG".into(),
        extension: "PNG".into(),
        size_bytes: 5000,
        size_label: String::new(),
        status: "synced".into(),
        modified_at: "2026-05-01T10:00:00Z".into(),
        last_accessed_at: None,
        added_to_library_at: None,
        version: 1,
        tags: vec!["Red".into(), "草图".into()],
        thumbnail_path: None,
        hardlink_group_id: None,
        hardlink_state: None,
        is_virtual: false,
        provider_id: None,
        provider_item_id: None,
        source_payload: None,
        local_absolute_path: None,
        work_folder: None,
        within_work: false,
    }
}

fn verdict(condition: serde_json::Value) -> Verdict {
    let metadata = serde_json::from_value(json!({
        "width": 1080, "height": 2400, "rating": 4, "shotAt": "2026-05-01T08:00:00Z",
        "palette": ["#b3434a"], "artists": ["林间", "海风"], "note": " "
    }))
    .expect("元数据");
    evaluate(
        &tree(condition),
        &Subject {
            repo_name: "库",
            asset: &asset(),
            metadata: &metadata,
            kind: Some("image"),
            progress: None,
            dimensions: ("width", "height"),
        },
    )
}

#[test]
fn unknown_never_turns_into_everything() {
    let unknown = json!({ "field": "asset.future", "op": "is", "value": "x" });
    let yes = json!({ "field": "tags", "op": "is", "value": "red" });
    let no = json!({ "field": "tags", "op": "is", "value": "blue" });
    assert_eq!(verdict(unknown.clone()), Verdict::Unknown);
    assert_eq!(verdict(json!({ "none": [unknown] })), Verdict::Unknown);
    assert_eq!(verdict(json!({ "all": [yes, unknown] })), Verdict::Unknown);
    assert_eq!(verdict(json!({ "all": [no, unknown] })), Verdict::No);
    assert_eq!(verdict(json!({ "any": [yes, unknown] })), Verdict::Yes);
    assert_eq!(verdict(json!({ "none": [yes, unknown] })), Verdict::No);
    assert_eq!(verdict(json!({ "all": [] })), Verdict::Yes);
    assert_eq!(verdict(json!({ "any": [] })), Verdict::No);

    // 新版本才有的写法原样留着，存回去不丢。
    let newer =
        json!({ "all": [{ "near": "a", "distance": 3 }, { "field": "tags", "op": "like" }] });
    assert_eq!(serde_json::to_value(tree(newer.clone())).unwrap(), newer);
    assert_eq!(verdict(newer.clone()), Verdict::Unknown);
    assert_eq!(unread_conditions(&tree(newer)).len(), 2);
}

#[test]
fn every_comparison_reads_its_field() {
    for (field, op, value) in [
        ("asset.sizeBytes", "gte", json!(5000)),
        ("asset.sizeBytes", "between", json!([null, 5000])),
        ("asset.extension", "is", json!(["png", "jpg"])),
        ("asset.kind", "is", json!("image")),
        ("asset.folder", "within", json!("海报")),
        ("asset.folder", "within", json!("")),
        (
            "asset.modifiedAt",
            "between",
            json!(["2026-05-01", "2026-05-01"]),
        ),
        ("asset.modifiedAt", "gt", json!("2026-04-30")),
        ("asset.text", "contains", json!("夏日 企划")),
        ("media.shape", "is", json!(["portrait"])),
        ("media.shape", "is", json!(["panorama"])),
        ("media.color", "near", json!("#b04048")),
        ("media.color", "near", json!("红色")),
        ("tags", "contains", json!("re")),
        ("rating", "gt", json!(3)),
        ("shotAt:month", "is", json!("2026-05")),
        ("artists", "is", json!("海风")),
        ("asset.addedAt", "empty", json!(null)),
        ("note", "empty", json!(null)),
        ("artists", "present", json!(null)),
        ("progress.percent", "empty", json!(null)),
    ] {
        let leaf = json!({ "field": field, "op": op, "value": value });
        assert_eq!(verdict(leaf.clone()), Verdict::Yes, "{leaf}");
    }
    for (field, op, value) in [
        ("asset.sizeBytes", "gt", json!(5000)),
        ("asset.modifiedAt", "gt", json!("2026-05-01")),
        ("asset.modifiedAt", "lt", json!("2026-05-01")),
        ("asset.folder", "within", json!("海")),
        ("asset.folder", "empty", json!(null)),
        ("shotAt", "withinDays", json!(1)),
        ("missing", "gte", json!(0)),
    ] {
        let leaf = json!({ "field": field, "op": op, "value": value });
        assert_eq!(verdict(leaf.clone()), Verdict::No, "{leaf}");
    }
    for (field, op, value) in [
        ("asset.sizeBytes", "contains", json!("5")),
        ("asset.sizeBytes", "between", json!([null, null])),
        ("asset.modifiedAt", "gte", json!("去年")),
        ("media.color", "near", json!("暖色")),
        ("tags", "is", json!([])),
        ("", "is", json!("x")),
    ] {
        let leaf = json!({ "field": field, "op": op, "value": value });
        assert_eq!(verdict(leaf.clone()), Verdict::Unknown, "{leaf}");
    }
}

#[test]
fn the_search_box_reads_and_or_not() {
    let word = |word: &str| json!({ "field": "asset.text", "op": "contains", "value": word });
    for (text, expected) in [
        ("", json!({ "all": [] })),
        (
            "海报 -草稿",
            json!({ "all": [word("海报"), { "none": [word("草稿")] }] }),
        ),
        ("\"夏日 企划\"", json!({ "all": [word("夏日 企划")] })),
        (
            "红 OR 橙 海报",
            json!({ "all": [{ "any": [word("红"), word("橙")] }, word("海报")] }),
        ),
        (
            "a | b | c",
            json!({ "all": [{ "any": [word("a"), word("b"), word("c")] }] }),
        ),
        (
            "-(a b) OR c",
            json!({ "all": [{ "any": [{ "none": [{ "all": [word("a"), word("b")] }] }, word("c")] }] }),
        ),
        // 词里面的横线不是「不要」，没写完的也照常找。
        ("a-b - OR", json!({ "all": [word("a-b"), word("-")] })),
        ("OR a) b (", json!({ "all": [word("a"), word("b")] })),
        ("for or", json!({ "all": [word("for"), word("or")] })),
    ] {
        assert_eq!(
            serde_json::to_value(parse_query(text)).unwrap(),
            expected,
            "{text}"
        );
    }
}
