//! 条件树的改动：拿掉、加「不要」、「并且」和「或」互换，位置跟着走。

use super::*;

fn tag(name: &str) -> Condition {
    Condition::field("tags", "is", name)
}

/// 改成「或」和前一条合，再改回「并且」；拿掉一条以后空的分组不留。
#[test]
fn joining_and_splitting_keep_the_condition_in_view() {
    let mut items = vec![tag("a"), tag("b"), Condition::none([tag("c")])];
    let path = either(&mut items, &[1]).expect("前面有一条");
    assert_eq!(path, [0, 1]);
    assert_eq!(items[0], Condition::any([tag("a"), tag("b")]));
    assert_eq!(either(&mut items, &path), None, "已经在「或」里");

    assert_eq!(also(&mut items, &path), [1]);
    assert_eq!(items, [tag("a"), tag("b"), Condition::none([tag("c")])]);

    // 第一条和后面一条合；「不要」的不参加。
    let path = either(&mut items, &[0]).expect("后面有一条");
    assert_eq!((path, items.len()), (vec![0, 0], 2));
    assert!(!can_join(&items, &[1]));
    assert!(!can_join(&items[1..], &[0]));

    assert_eq!(remove(&mut items, &[1, 0]), Some(tag("c")));
    assert_eq!(remove(&mut items, &[0, 0]), Some(tag("a")));
    assert_eq!(items, [tag("b")]);
}

/// 「不要」只管这一条：同组里别的照旧。
#[test]
fn negation_moves_only_one_condition() {
    let mut items = vec![tag("a"), Condition::none([tag("b"), tag("c")])];
    assert_eq!(negate(&mut items, &[0], true), [0, 0]);
    assert!(negated(&items, &[0, 0]));
    assert_eq!(negate(&mut items, &[1, 0], false), [2]);
    assert_eq!(
        items,
        [
            Condition::none([tag("a")]),
            Condition::none([tag("c")]),
            tag("b")
        ]
    );
    assert_eq!(leaves(&items, &[1]), [vec![1, 0]]);
    assert_eq!(first_leaf(&items, &[0]), [0, 0]);
    assert_eq!(at(&items, &[7]), None);
}

/// 标签各成一条，别的字段几个取值写在一条里；都去掉以后不留空条件。
#[test]
fn toggling_values_keeps_one_condition_per_field() {
    let mut items = Vec::new();
    for value in ["png", "JPG"] {
        toggle(&mut items, fields::EXTENSION, value);
        toggle(&mut items, fields::TAGS, value);
    }
    assert_eq!(items.len(), 3);
    assert_eq!(chosen(&items, fields::EXTENSION), ["png", "JPG"]);
    toggle(&mut items, fields::EXTENSION, "jpg");
    toggle(&mut items, fields::EXTENSION, "png");
    toggle(&mut items, fields::TAGS, "png");
    toggle(&mut items, fields::TAGS, "  ");
    assert_eq!(
        items,
        [Condition::field("tags", "is", vec!["JPG".to_string()])]
    );
}

/// 滑块算出来的长小数存进库再读出来一位不差，不然每次重查都以为条件被别处改过，正在改的浮层会关掉。
#[test]
fn numbers_survive_being_stored() {
    for step in 1..500 {
        let number = 50_000.0 * 1.0371_f64.powi(step);
        let before = Condition::field("asset.sizeBytes", "gte", number);
        let text = serde_json::to_string(&before).expect("write");
        let after: Condition = serde_json::from_str(&text).expect("read");
        assert_eq!(after, before);
    }
}
