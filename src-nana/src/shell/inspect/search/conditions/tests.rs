//! 条件清单的测试：列哪几枚、标题怎么写、逐条去掉连草稿一起清。

use super::*;
use crate::shell::acceptance_gap_models;

fn model() -> ShellViewModel {
    let mut model = acceptance_gap_models()
        .into_iter()
        .find(|(name, _)| *name == "live-files-plain")
        .expect("场景")
        .1;
    model.inspect.search_ui.filter.scope.path.clear();
    model
}

fn labels(model: &ShellViewModel) -> Vec<String> {
    list(model).into_iter().map(|item| item.label).collect()
}

/// 没有条件时什么都不列，文件夹本身不算条件；有了条件才把文件夹摆在最前。
#[test]
fn the_folder_is_listed_only_next_to_other_conditions() {
    let mut model = model();
    model.inspect.search_ui.filter.scope.path = "图片/海报".into();
    assert!(labels(&model).is_empty());
    model.inspect.filters.colors = vec!["红色".into()];
    model.inspect.query = " 海 ".into();
    assert_eq!(labels(&model), ["海报", "红色", "「海」"]);
    model.inspect.search_ui.everywhere = true;
    assert_eq!(labels(&model), ["红色", "「海」"], "全部资源库里没有文件夹");
}

#[test]
fn the_title_reads_like_a_sentence() {
    let mut model = model();
    model.inspect.filters.colors = vec!["红色".into()];
    assert_eq!(title(&model), "红色的素材");
    model.inspect.filters.colors.push("蓝色".into());
    model.inspect.filters.min_rating = Some(4.0);
    model.inspect.search_ui.filter.scope.path = "角色".into();
    assert_eq!(title(&model), "角色里红色或蓝色、四星以上的素材");
    model.inspect.filters.tags = vec!["人物".into()];
    assert_eq!(title(&model), "角色里符合 4 个条件的素材");
    model.inspect.filters.colors.clear();
    model.inspect.query = "海".into();
    assert_eq!(
        title(&model),
        "角色里四星以上、有「人物」标签、提到「海」的素材"
    );
    model.inspect.filters = SearchFilters::default();
    model.inspect.query.clear();
    model.inspect.filters.asset_kinds = vec!["未知".into()];
    assert_eq!(title(&model), "角色里的未知");
}

/// 每一枚都能单独去掉；去掉以后别的不动，输入框里的草稿也没了。
#[test]
fn removing_a_condition_leaves_the_others() {
    let mut model = model();
    model.inspect.query = "海".into();
    model.inspect.search_ui.filter.scope.path = "角色".into();
    let filters = &mut model.inspect.filters;
    filters.asset_kinds = vec!["anime".into()];
    filters.colors = vec!["红色".into()];
    filters.shapes = vec!["横版".into()];
    filters.min_rating = Some(3.0);
    filters.tags = vec!["甲".into()];
    filters.exclude_tags = vec!["乙".into(), "丙".into()];
    filters.exclude_formats = vec!["psd".into()];
    filters.exclude_query = "草稿".into();
    filters.limit = Some(20);
    facets::toggle(filters, "year", "2024");
    model.inspect.search_ui.draft.exclude_query = "草稿".into();
    model.inspect.search_ui.draft.limit = "20".into();
    let mut left = list(&model);
    assert_eq!(left.len(), 13);
    // 从后往前去掉，文件夹最后跟着别的条件一起不见。
    while left.len() > 1 {
        let gone = left.pop().expect("还有");
        remove(&mut model.inspect, &gone.condition);
        if left.len() == 1 {
            break;
        }
        assert_eq!(list(&model), left, "去掉「{}」动了别的", gone.label);
    }
    assert!(list(&model).is_empty());
    assert_eq!(model.inspect.search_ui.draft.exclude_query, "");
    assert_eq!(model.inspect.search_ui.draft.limit, "");
    assert_eq!(model.inspect.search_ui.draft.exclude_tags, "");
}
