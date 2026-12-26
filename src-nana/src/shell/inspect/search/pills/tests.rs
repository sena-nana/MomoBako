//! 小片和标题怎么写条件的测试。

use serde_json::json;

use super::*;
use crate::backend::services::repository::parse_query;
use crate::shell::acceptance_scene;
use crate::shell::conditions::items_of;

fn model(items: Vec<Condition>) -> ShellViewModel {
    let mut model = acceptance_scene("live-files-plain");
    model.inspect.criteria.items = items;
    model
}

fn big() -> Condition {
    Condition::field("asset.sizeBytes", "gte", json!(5 * 1024 * 1024))
}

fn portrait() -> Condition {
    Condition::field(fields::SHAPE, "is", vec!["portrait"])
}

/// 画板上的那几枚：大小、形状、「甲 或 乙」和「不要丙」，只有单独一种颜色带色点。
#[test]
fn pills_write_each_condition_in_a_few_words() {
    let tag = |name: &str| Condition::field(fields::TAGS, "is", vec![name]);
    let model = model(vec![
        big(),
        portrait(),
        Condition::any([tag("人物"), tag("场景")]),
        Condition::none([tag("已用过")]),
        Condition::field(fields::COLOR, "near", vec!["红色"]),
    ]);
    let pills = list(&model);
    let labels = pills.iter().map(|pill| pill.label.as_str());
    assert_eq!(
        labels.collect::<Vec<_>>(),
        ["5 MB 以上", "竖图", "人物 或 场景", "不要 已用过", "红色"]
    );
    let dots = pills.iter().filter_map(|pill| pill.color.as_deref());
    assert_eq!(dots.collect::<Vec<_>>(), ["红色"]);
}

#[test]
fn the_title_reads_as_one_phrase_and_counts_when_there_are_many() {
    assert_eq!(title(&model(vec![big(), portrait()])), "5 MB 以上的竖图");
    let unused = Condition::none([Condition::field(fields::TAGS, "is", vec!["已用过"])]);
    assert_eq!(
        title(&model(vec![big(), portrait(), unused.clone()])),
        "5 MB 以上的竖图",
        "不要的写在小片上"
    );
    assert_eq!(title(&model(vec![unused])), "不要 已用过的素材");
    let words = items_of(parse_query("雾 海"));
    let many = [vec![big(), portrait()], words, vec![big()]].concat();
    assert_eq!(title(&model(many)), "符合 4 个条件的竖图");
}
