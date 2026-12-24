//! 按取值筛选的测试：统计请求什么时候发、过期和失败怎么处理、换文件夹清什么留什么、存成智能文件夹填什么。

use std::cell::RefCell;

use super::*;
use crate::backend::services::repository::FacetValue;
use crate::shell::{InspectMessage, ShellMessage, acceptance_gap_models};

fn scene(name: &str) -> ShellViewModel {
    acceptance_gap_models()
        .into_iter()
        .find(|(scene, _)| *scene == name)
        .map(|(_, model)| model)
        .expect("场景")
}

/// 走完启动、开着更多条件、停在「音乐」文件夹的模型。
fn music() -> ShellViewModel {
    scene("filter-facets-loading")
}

fn send(model: &mut ShellViewModel, message: InspectMessage) {
    model.reduce(ShellMessage::Inspect(message));
}

fn pick(model: &mut ShellViewModel, key: &str, value: &str) {
    send(
        model,
        InspectMessage::ToggleFacet {
            key: key.into(),
            value: value.into(),
        },
    );
}

/// 排下的统计和搜索请求。
fn queued(model: &mut ShellViewModel) -> (Option<(u64, FacetJob)>, Option<SearchRequestDraft>) {
    let mut found = (None, None);
    for effect in model.inspect.take_effects() {
        match effect {
            InspectEffect::LoadFacets { generation, job } => found.0 = Some((generation, job)),
            InspectEffect::Search { request, .. } => found.1 = Some(request),
            _ => {}
        }
    }
    found
}

fn facet(key: &str, values: &[(&str, usize)]) -> Facet {
    Facet {
        key: key.into(),
        values: values
            .iter()
            .map(|(value, count)| FacetValue {
                value: value.to_string(),
                count: *count,
            })
            .collect(),
        distinct: values.len(),
        missing: 0,
    }
}

/// 文件夹里都是 flac 的应答，记下每次问了哪些字段。
fn answer(job: FacetJob, asked: &RefCell<Vec<Vec<String>>>) -> FacetBoard {
    load(job, |ask| {
        asked.borrow_mut().push(ask.fields.clone());
        assert_eq!(ask.request.path_prefix.as_deref(), Some("音乐"));
        Ok(FacetResponse {
            repo_id: "repo".into(),
            total: 3,
            facets: ask
                .fields
                .iter()
                .map(|field| match field.as_str() {
                    "extension" => facet(field, &[("flac", 3)]),
                    "artist" => facet(field, &[("林间", 2), ("北纬", 1)]),
                    _ => facet(field, &[]),
                })
                .collect(),
        })
    })
    .expect("统计")
}

/// 先认类型再问这种类型的字段；同一个文件夹里换条件时不再认一次。
#[test]
fn facets_follow_the_library_kind_and_reload_after_a_toggle() {
    let mut model = music();
    model.inspect.search_ui.filter.retry();
    send(&mut model, InspectMessage::ToggleMoreFilters);
    let (Some((generation, job)), None) = queued(&mut model) else {
        panic!("应只有统计请求");
    };
    let asked = RefCell::default();
    let board = answer(job, &asked);
    assert_eq!(
        asked.take(),
        [
            vec!["libraryKind", "extension"],
            vec!["artist", "album", "genre", "year", "codec", "extension"]
        ]
    );
    send(
        &mut model,
        InspectMessage::FacetsLoaded {
            generation,
            result: Ok(board),
        },
    );
    assert!(!model.inspect.search_ui.filter.loading);
    assert!(queued(&mut model).0.is_none(), "条件没变不重复统计");

    pick(&mut model, "artist", "林间");
    let (Some((_, job)), None) = queued(&mut model) else {
        panic!("点芯片以后应重新统计，结果由网格自己查");
    };
    let search = &model.sidebar.filter_view().expect("看着结果").request;
    assert_eq!(search.path_prefix.as_deref(), Some("音乐"));
    assert_eq!(search.facet_filters[0].values, ["林间"]);
    answer(job, &asked);
    assert_eq!(asked.take().len(), 1, "类型已经认过");
    let board = model.inspect.search_ui.filter.board.as_ref().expect("统计");
    assert_eq!(board.folder.extensions, ["flac"], "类型候选按整个文件夹列");
    pick(&mut model, "artist", "北纬");
    assert_eq!(model.inspect.filters.facets[0].values, ["林间", "北纬"]);
    pick(&mut model, "artist", "林间");
    pick(&mut model, "artist", "北纬");
    assert!(model.inspect.filters.facets.is_empty(), "不留空条件");
    pick(&mut model, "artist", "Mori");
    pick(&mut model, "artist", "MORI");
    assert!(model.inspect.filters.facets.is_empty(), "取消时不分大小写");
}

/// 过期的结果丢掉；失败写明原因、能重试，上一份结果还在。
#[test]
fn stale_results_are_dropped_and_failures_can_be_retried() {
    let mut model = music();
    pick(&mut model, "artist", "林间");
    let (old, _) = queued(&mut model).0.expect("统计请求");
    pick(&mut model, "artist", "北纬");
    let (generation, job) = queued(&mut model).0.expect("统计请求");
    let loaded = |generation, result| InspectMessage::FacetsLoaded { generation, result };
    send(&mut model, loaded(old, Err("过期".into())));
    let state = &model.inspect.search_ui.filter;
    assert!(state.loading && state.error.is_empty());
    let board = answer(job, &RefCell::default());
    send(&mut model, loaded(generation, Ok(board)));
    pick(&mut model, "artist", "北纬");
    let (generation, _) = queued(&mut model).0.expect("统计请求");
    send(&mut model, loaded(generation, Err("数据库忙".into())));
    let state = &model.inspect.search_ui.filter;
    assert!(state.error == "数据库忙" && state.board.is_some() && !state.loading);
    assert!(queued(&mut model).0.is_none(), "失败以后不自己反复试");
    send(&mut model, InspectMessage::RetryFacets);
    assert!(queued(&mut model).0.is_some());
    assert!(model.inspect.search_ui.filter.error.is_empty());
}

/// 看着结果换范围：取值是上一个文件夹里的，清掉；查询和其余条件留着，按新文件夹重看。
/// 已经离开结果的，条件全都不留；进出回收站不算换文件夹。
#[test]
fn changing_folder_clears_facets_and_follows_the_results() {
    let mut model = music();
    model.inspect.query = "雾".into();
    model.inspect.filters.tags = vec!["收藏".into()];
    pick(&mut model, "artist", "林间");
    assert_eq!(model.workspace.panel, WorkspacePanel::SmartFolder);
    model.files.current_path = "图片".into();
    settle(&mut model);
    assert!(model.inspect.filters.facets.is_empty());
    assert_eq!(model.inspect.query, "雾");
    assert_eq!(model.inspect.filters.tags, ["收藏"]);
    let view = model.sidebar.filter_view().expect("还在看结果");
    assert_eq!(view.request.path_prefix.as_deref(), Some("图片"));
    assert!(queued(&mut model).0.is_some(), "按新文件夹重新统计");

    model.workspace.panel = WorkspacePanel::Files;
    settle(&mut model);
    assert!(model.inspect.query.is_empty() && model.inspect.filters.tags.is_empty());
}

/// 打开命中换到它所在的文件夹时，条件和范围都留着，回到搜索接着用。
#[test]
fn opening_a_hit_keeps_the_scope() {
    let mut model = music();
    pick(&mut model, "artist", "林间");
    model.inspect.take_effects();
    model.inspect.search_ui.filter.hit_folder = Some("音乐/林间".into());
    model.files.current_path = "音乐/林间".into();
    settle(&mut model);
    assert_eq!(model.inspect.filters.facets.len(), 1);
    assert_eq!(model.inspect.search_ui.filter.scope.path, "音乐");
    assert!(queued(&mut model).0.is_none());
}

/// 只有查询时也在当前文件夹里找；明说在全部资源库里找才不带范围，存下来也没有路径。
#[test]
fn a_plain_query_stays_in_the_folder_unless_everywhere() {
    let mut model = music();
    model.inspect.query = "雾".into();
    let repo = model.workspace.active_repo_id.clone();
    let here = model.inspect.search_request(repo.as_deref());
    assert_eq!(here.repo_id, repo);
    assert_eq!(here.path_prefix.as_deref(), Some("音乐"));
    model.inspect.search_ui.everywhere = true;
    send(&mut model, InspectMessage::RunSearch);
    let search = queued(&mut model).1.expect("搜索请求");
    assert_eq!((search.repo_id, search.path_prefix), (None, None));
}

/// 存为智能文件夹：条件都填好，名字留给用户；保存出来的条件和搜索的一致。
#[test]
fn saving_prefills_every_condition() {
    let mut model = music();
    send(&mut model, InspectMessage::SaveAsSmartFolder);
    assert!(!model.sidebar.smart_draft.open, "没有条件时不打开");
    model.inspect.query = " 雾 ".into();
    model.inspect.filters.tags = vec!["收藏".into(), "夜里".into()];
    model.inspect.filters.colors = vec!["红色".into()];
    model.inspect.filters.asset_kinds = vec!["audio".into()];
    model.inspect.filters.min_rating = Some(4.0);
    model.inspect.filters.number_filters = "durationMs=1000..".into();
    model.inspect.filters.exclude_path_prefixes = "音乐/旧".into();
    model.inspect.filters.limit = Some(50);
    pick(&mut model, "artist", "林间");
    let search = model
        .sidebar
        .filter_view()
        .expect("看着结果")
        .request
        .clone();
    send(&mut model, InspectMessage::SaveAsSmartFolder);
    let draft = &model.sidebar.smart_draft;
    assert!(draft.open && draft.name.is_empty());
    let filter = model.sidebar.smart_create_request("repo").filter;
    assert_eq!(filter.query.as_deref(), Some("雾"));
    assert_eq!(filter.path_prefix.as_deref(), Some("音乐"));
    assert_eq!(filter.tags.as_deref(), Some(&search.tags[..]));
    assert_eq!(filter.colors, Some(vec!["红色".into()]));
    assert_eq!(filter.asset_kinds, Some(vec!["audio".into()]));
    assert_eq!(filter.min_rating, Some(4.0));
    assert_eq!(filter.number_filters.map(|items| items.len()), Some(1));
    assert_eq!(filter.exclude_path_prefixes, Some(vec!["音乐/旧".into()]));
    assert_eq!(filter.limit, Some(50));
    assert_eq!(filter.facet_filters, Some(search.facet_filters));
}

/// 结果行的封面报给文件表面去解码；没有纹理之前不画。
#[test]
fn covers_of_the_results_are_queued_for_decoding() {
    let mut model = scene("search-results");
    let cover = "/缓存/夜航.webp".to_string();
    model.inspect.results[0].thumbnail_path = Some(cover.clone());
    settle(&mut model);
    assert!(model.files.listed_thumbnails().contains(&cover));
    assert!(model.files.undecoded_thumbnail_paths().contains(&cover));
    assert!(!model.files.cover_ready(&cover));
}
