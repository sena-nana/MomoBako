//! 搜索条件、点选、清空、评分、排序和快捷方式的测试。

use super::*;
use crate::backend::services::repository::SearchSort;

/// 点预览里的颜色块只按这种颜色找：原来的查询和条件都不带上。
#[test]
fn a_swatch_searches_by_that_color_only() {
    let mut state = InspectState::default();
    state.criteria.items = vec![words("peach")];
    state.reduce(
        Some("repo"),
        InspectMessage::ToggleValue {
            field: "media.shape".into(),
            value: "square".into(),
        },
    );
    state.reduce(Some("repo"), InspectMessage::SearchColor("#B14248".into()));
    let request = last_search(&mut state);
    assert_eq!(request, [color("#B14248")]);
    assert!(state.search_ui.reveal_panel, "切到搜索结果");
}

#[test]
fn search_criteria_follow_the_filter_rules() {
    let mut state = InspectState::default();
    state.results = vec![row("repo", "old", "old.png")];
    state.reduce(Some("repo"), InspectMessage::RunSearch);
    assert!(state.results.is_empty(), "没有条件时清空结果");
    assert!(state.effects.is_empty(), "没有条件时不发请求");

    state.criteria.items = vec![words("peach")];
    state.reduce(Some("repo"), InspectMessage::RunSearch);
    let request = last_search(&mut state);
    assert_eq!(request, [words("peach")]);

    state.reduce(
        Some("repo"),
        InspectMessage::ToggleValue {
            field: "media.color".into(),
            value: " red ".into(),
        },
    );
    state.reduce(
        Some("repo"),
        InspectMessage::ToggleValue {
            field: "media.shape".into(),
            value: "square".into(),
        },
    );
    let request = last_search(&mut state);
    let square = Condition::field(fields::SHAPE, "is", vec!["square"]);
    assert_eq!(request, [words("peach"), color("red"), square]);

    state.results = vec![row("repo", "kept", "kept.png")];
    state.search_generation = 4;
    state.reduce(
        None,
        InspectMessage::SearchFinished {
            generation: 3,
            result: Ok(SearchPage::default()),
        },
    );
    assert_eq!(state.results.len(), 1, "过期结果不覆盖");
    state.reduce(
        None,
        InspectMessage::SearchFinished {
            generation: 4,
            result: Err("搜索失败".into()),
        },
    );
    assert_eq!(state.results.len(), 1, "失败保留上一批结果");
    assert_eq!(state.search_error, "搜索失败");

    let mut missing = InspectState::default();
    missing.results = vec![row("repo", "kept", "kept.png")];
    missing.reduce(
        None,
        InspectMessage::ToggleValue {
            field: "tags".into(),
            value: "peach".into(),
        },
    );
    assert!(missing.results.is_empty(), "筛选却没有活动仓库时清空结果");
    assert!(missing.effects.is_empty());

    let mut read_only = InspectState::default();
    read_only.reduce(
        Some("repo"),
        InspectMessage::ToggleValue {
            field: "tags".into(),
            value: "peach".into(),
        },
    );
    assert_eq!(
        read_only.criteria.chosen(fields::TAGS),
        ["peach"],
        "筛选不写数据，只读仓库也能用"
    );
    assert!(read_only.search_ui.reveal_panel, "看结果");
}

/// 跑完的带条件搜索哪怕没有命中也记为已搜索；清空条件、筛选缺仓库或切换资源库后回到等条件。
#[test]
fn finished_search_without_hits_is_not_waiting_for_criteria() {
    let finish = |state: &mut InspectState, result: Result<SearchPage, String>| {
        let generation = state.search_generation;
        state.reduce(
            Some("repo"),
            InspectMessage::SearchFinished { generation, result },
        );
    };
    let mut state = InspectState::default();
    state.search_ui.everywhere = true;
    assert!(!state.searched);
    state.criteria.items = vec![words("不存在的文件")];
    state.reduce(Some("repo"), InspectMessage::RunSearch);
    assert!(state.searching && !state.searched, "请求还没返回");
    finish(&mut state, Ok(SearchPage::default()));
    assert!(state.searched && state.results.is_empty(), "跑完没有命中");

    state.reduce(Some("repo"), InspectMessage::RunSearch);
    finish(&mut state, Err("索引损坏".into()));
    assert_eq!(state.search_error, "索引损坏");

    state.criteria.items.clear();
    state.reduce(Some("repo"), InspectMessage::RunSearch);
    assert!(
        !state.searched && state.search_error.is_empty(),
        "没有条件时回到等条件"
    );

    state.criteria.items = vec![words("封面")];
    state.reduce(Some("repo"), InspectMessage::RunSearch);
    finish(&mut state, Ok(SearchPage::default()));
    state.reduce(
        None,
        InspectMessage::ToggleValue {
            field: "tags".into(),
            value: "参考".into(),
        },
    );
    assert!(!state.searched, "筛选缺活动仓库时没有发请求");

    state.reduce(Some("repo"), InspectMessage::RunSearch);
    finish(&mut state, Ok(SearchPage::default()));
    assert!(state.searched);
    state.reset_search();
    assert!(!state.searched, "切换资源库清空搜索");
}

#[test]
fn toggling_twice_removes_the_value() {
    let mut state = InspectState::default();
    state.reduce(
        Some("repo"),
        InspectMessage::ToggleValue {
            field: "media.color".into(),
            value: "red".into(),
        },
    );
    assert_eq!(state.criteria.chosen(fields::COLOR), ["red"]);
    state.reduce(
        Some("repo"),
        InspectMessage::ToggleValue {
            field: "media.color".into(),
            value: " RED ".into(),
        },
    );
    assert!(state.criteria.is_empty(), "不分大小写和两头的空白");
    state.reduce(
        Some("repo"),
        InspectMessage::ToggleValue {
            field: "tags".into(),
            value: "   ".into(),
        },
    );
    assert!(
        state.criteria.chosen(fields::TAGS).is_empty(),
        "空白值不改条件"
    );
}

/// 清除把条件和顺序一起去掉，不收起面板。
#[test]
fn clear_drops_every_condition_and_the_order() {
    let mut state = InspectState::default();
    state.reduce(Some("repo"), InspectMessage::ToggleFilterBar);
    state.criteria.items = vec![words("peach"), color("red")];
    state.reduce(Some("repo"), InspectMessage::SetSort(by_rating()));
    state.reduce(Some("repo"), InspectMessage::ClearFilters);
    assert!(state.criteria.is_empty() && state.criteria.sort.is_empty());
    assert!(state.filter_bar_open);
}

#[test]
fn zero_stars_means_any_rating() {
    let mut state = InspectState::default();
    state.reduce(Some("repo"), InspectMessage::SetMinimumRating(Some(3.0)));
    assert_eq!(state.criteria.rating(), 3.0);
    state.reduce(Some("repo"), InspectMessage::SetMinimumRating(Some(4.0)));
    assert_eq!(state.criteria.items.len(), 1, "换成新的一条");
    state.reduce(Some("repo"), InspectMessage::SetMinimumRating(Some(0.0)));
    assert!(state.criteria.is_empty());
}

/// 快捷方式只换它说到的字段，别的条件留着，顺序照它的。
#[test]
fn a_shortcut_replaces_only_its_own_fields() {
    let kind = |id: &str| Condition::field(fields::KIND, "is", vec![id]);
    let mut state = InspectState::default();
    state.criteria.items = vec![kind("image"), words("试听")];
    state.reduce(
        Some("repo"),
        InspectMessage::ApplyShortcut {
            conditions: vec![kind("asmr")],
            sort: by_rating(),
        },
    );
    assert_eq!(state.criteria.items, [words("试听"), kind("asmr")]);
    assert_eq!(state.criteria.sort, by_rating());
}

fn by_rating() -> Vec<SearchSort> {
    vec![SearchSort {
        field: "rating".into(),
        direction: "desc".into(),
    }]
}
