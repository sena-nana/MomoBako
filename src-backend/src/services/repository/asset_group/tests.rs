//! 成组规则、次序和缺号。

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
                kinds.seed("a", Some("anime"), &metadata).expect("成组")
            })
            .collect::<Vec<_>>();
        missing_numbers(seeds.iter())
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

/// 卷和话都能编号：只有卷时数卷，既有卷又有话的按话，混着时不说量词也不说缺哪几号。
#[test]
fn a_group_can_be_numbered_by_volume_or_chapter() {
    let kind = json!({ "id": "manga", "group": {
        "label": "漫画", "by": ["title"], "title": "title",
        "order": ["volumeNumber", "chapterNumber"], "unit": ["卷", "话"]
    } });
    let kinds = AssetKinds::declared_by([("manga", &kind)].into_iter());
    let seeds = |numbers: &[(Option<i64>, Option<f64>)]| {
        numbers
            .iter()
            .map(|(volume, chapter)| {
                let metadata =
                    json!({ "title": "A", "volumeNumber": volume, "chapterNumber": chapter });
                let metadata = serde_json::from_value(metadata).unwrap();
                kinds.seed("a", Some("manga"), &metadata).expect("成组")
            })
            .collect::<Vec<_>>()
    };
    let told = |numbers: &[(Option<i64>, Option<f64>)]| {
        let seeds = seeds(numbers);
        (group_unit(seeds.iter()), missing_numbers(seeds.iter()))
    };
    let unit = |word: &str| Some(word.to_string());
    assert_eq!(
        told(&[(Some(1), None), (Some(3), None)]),
        (unit("卷"), vec![2])
    );
    assert_eq!(
        told(&[
            (Some(1), Some(1.0)),
            (Some(1), Some(2.0)),
            (None, Some(4.0))
        ]),
        (unit("话"), vec![3])
    );
    assert_eq!(told(&[(Some(1), None), (None, Some(9.0))]), (None, vec![]));
    assert_eq!(told(&[(None, None), (None, None)]), (None, vec![]));
    let half = seeds(&[(Some(2), Some(9.5))]);
    assert_eq!(half[0].number(), None, "9.5 话不能退回成第 2 卷");
}
