//! 仓库状态拆开、拼回，和分批写来时收没收齐。没收齐的是全进程共用的，每个测试用自己的根目录。

use serde_json::{json, Value};

use super::*;

fn part(root: &str, write: &str, index: usize, last: bool, entries: &[Value]) -> Value {
    json!({
        "repoRoot": root, "config": {}, "writeId": write, "index": index, "last": last,
        "entries": entries,
    })
}

fn sample() -> Value {
    json!({
        "directoryMetadataByPath": { "a": { "protected": true }, "a/b": { "protected": false } },
        "tagGroups": [{ "name": "二" }, { "name": "一" }],
    })
}

#[test]
fn a_state_survives_being_taken_apart() {
    let entries = entries(sample());
    assert_eq!(entries.len(), 4);
    assert_eq!(gather(entries), Ok(sample()));
    assert_eq!(
        gather(super::entries(json!({ "quickAccess": [] }))),
        Ok(json!({}))
    );
    assert!(gather(vec![json!({ "value": 1 })]).is_err());
}

#[test]
fn nothing_is_handed_over_until_the_last_part() {
    let all = entries(sample());
    let collect = |index, last, entries| collect_part(&part("/whole", "w", index, last, entries));
    assert_eq!(collect(0, false, &all[..1]), Ok(None));
    assert_eq!(collect(1, false, &all[1..3]), Ok(None));
    assert_eq!(collect(2, true, &all[3..]), Ok(Some(sample())));
    // 已经交出去了，不会再写第二次。
    assert!(collect(2, true, &all[3..]).is_err());
    assert_eq!(collect(0, true, &all), Ok(Some(sample())));
}

#[test]
fn a_write_with_a_gap_is_refused() {
    let all = entries(sample());
    let collect = |write, index, last| collect_part(&part("/gap", write, index, last, &all));
    assert_eq!(collect("one", 0, false), Ok(None));
    assert!(collect("one", 2, true).is_err(), "少了第 1 批");
    // 另一次写从头开始，前一次剩下的就不算了。
    assert_eq!(collect("two", 0, false), Ok(None));
    assert!(collect("one", 1, true).is_err());
    assert!(collect("two", 1, true).is_ok_and(|state| state.is_some()));
}
