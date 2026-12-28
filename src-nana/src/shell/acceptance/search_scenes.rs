//! 搜索与筛选的对照场景：标题栏搜索框的建议和更多条件、按条件看的网格，以及在全部资源库里找的命中列表。
//!
//! 数据来自固定夹具：
//! 仓库「默认资源库」，根目录有 `assets/`、`cover.png` 和 `notes/page.pdf`（`shell/acceptance/base_scene.rs` 的底子）。
//! 带标签的夹具里 cover.png 是「封面、参考」、红色横版，page.pdf 是「文档」、#3fa796 竖版，标签和扩展名
//! 候选经仓库摘要进来；搜索固定命中 cover.png，元数据带 4 星评分。
//! `search-no-library` 不从这份底子起步：资源库列表是空的，只切到搜索面板。
//! `search-failed` 仍从这份底子起步：有资源库，搜索在领域服务没起来时失败，只显示交回的原因。

use std::collections::BTreeMap;

use serde_json::Value;

use super::super::conditions::{fields, items_of};
use super::super::files::VirtualQuery;
use super::super::inspect::{InspectMessage, SearchPage, SearchRow, search};
use super::super::sidebar::{SidebarEffect, SmartFolderResult};
use super::super::{FileRow, FinderMessage, SidebarMessage};
use super::super::{InspectEffect, ShellMessage, ShellPage, ShellViewModel, WorkspacePanel};
use super::Scene;
use super::base_scene::{Base, REPO_ID, dir, tagged_file};
use super::facet_scenes::answer;
use crate::backend::services::repository::{Condition, parse_query};

/// 本面板的离屏对照场景。
pub(super) const SCENES: &[Scene] = &[
    ("filter-bar", filter_bar_scene),
    ("filter-bar-active", filter_bar_active_scene),
    ("search-suggest", search_suggest_scene),
    ("search-conditions", search_conditions_scene),
    ("search-results", search_results_scene),
    ("search-empty", search_empty_scene),
    ("search-failed", search_failed_scene),
    ("search-no-library", search_no_library_scene),
];

/// 打开搜索框面板并展开更多条件：只有格式能按取值选，没有标签、颜色和形状候选。
fn filter_bar_scene() -> ShellViewModel {
    let mut model = search_page(false);
    open_filters(&mut model);
    model
}

/// 已选 png、红色和 3 星+，候选里有标签、颜色和形状。
fn filter_bar_active_scene() -> ShellViewModel {
    let mut model = search_page(true);
    model.inspect.criteria.items = vec![
        Condition::field(fields::EXTENSION, "is", vec!["png".to_string()]),
        red(),
    ];
    model.reduce(ShellMessage::Inspect(InspectMessage::SetMinimumRating(
        Some(3.0),
    )));
    answer_grid(&mut model, &["cover.png"]);
    open_filters(&mut model);
    model
}

/// 已经选了红色，正在打「参」：建议里有标签和照原文找，数量已经数回来。
fn search_suggest_scene() -> ShellViewModel {
    let mut model = search_page(true);
    model.reduce(ShellMessage::Inspect(InspectMessage::ToggleValue {
        field: fields::COLOR.into(),
        value: "红色".into(),
    }));
    answer_grid(&mut model, &["cover.png"]);
    model.reduce(ShellMessage::Finder(FinderMessage::SetText("参".into())));
    let counting = super::await_inspect_effect(&mut model, |effect| match effect {
        InspectEffect::CountText { generation, .. } => Some(generation),
        _ => None,
    });
    match counting {
        Some(generation) => model.reduce(ShellMessage::Finder(FinderMessage::TextCounted {
            generation,
            result: Ok(1),
        })),
        None => eprintln!("Nana 搜索建议场景没有等到数量请求"),
    }
    model
}

/// 按条件看的网格：红色、四星以上，标题照条件写。
fn search_conditions_scene() -> ShellViewModel {
    let mut model = search_page(true);
    model.inspect.criteria.items = vec![red()];
    model.reduce(ShellMessage::Inspect(InspectMessage::SetMinimumRating(
        Some(4.0),
    )));
    answer_grid(&mut model, &["cover.png"]);
    model
}

/// 在全部资源库里找「封面」，命中 cover.png。
fn search_results_scene() -> ShellViewModel {
    let mut model = search_page(true);
    let hit = cover_hit(&model);
    search_everywhere(&mut model, "封面", Ok(vec![hit]));
    model
}

/// 答好按条件的查询，结果是现在这个目录里的这几个文件。
fn answer_grid(model: &mut ShellViewModel, paths: &[&str]) {
    let rows = model
        .files
        .rows
        .iter()
        .filter(|row| paths.contains(&row.path.as_str()))
        .cloned()
        .collect();
    answer_filter(model, rows);
}

/// 答好按条件的查询。
pub(super) fn answer_filter(model: &mut ShellViewModel, rows: Vec<FileRow>) {
    answer_view(model, rows, |effect| match effect {
        SidebarEffect::QueryFilter { view_id, .. } => Some(view_id),
        _ => None,
    });
}

/// 答好打开智能文件夹的查询。
pub(super) fn answer_smart_folder(model: &mut ShellViewModel, rows: Vec<FileRow>) {
    answer_view(model, rows, |effect| match effect {
        SidebarEffect::QuerySmartFolder {
            smart_folder_id, ..
        } => Some(smart_folder_id),
        _ => None,
    });
}

fn answer_view(
    model: &mut ShellViewModel,
    rows: Vec<FileRow>,
    asked: impl Fn(SidebarEffect) -> Option<String>,
) {
    let effects = model.sidebar.take_effects().into_iter().rev();
    let Some(view_id) = effects.into_iter().find_map(asked) else {
        eprintln!("Nana 搜索场景没有等到按条件的查询");
        return;
    };
    model.reduce(ShellMessage::Sidebar(
        SidebarMessage::SidebarSmartFolderQueried {
            repo_id: REPO_ID.into(),
            smart_folder_id: view_id,
            seq: model.sidebar.query_seq(),
            result: Ok(SmartFolderResult {
                name: String::new(),
                query: Default::default(),
                unread: Vec::new(),
                found: VirtualQuery {
                    count: rows.len(),
                    rows,
                    ..VirtualQuery::default()
                },
            }),
        },
    ));
}

/// 在全部资源库里找，并交回结果。
fn search_everywhere(
    model: &mut ShellViewModel,
    text: &str,
    result: Result<Vec<SearchRow>, String>,
) {
    model.inspect.search_ui.everywhere = true;
    model.inspect.search_ui.reveal_panel = true;
    model.inspect.criteria.items = items_of(parse_query(text));
    model.reduce(ShellMessage::Inspect(InspectMessage::RunSearch));
    let asked = model.inspect.take_effects().into_iter();
    let asked = asked
        .filter_map(|effect| match effect {
            InspectEffect::Search { generation, .. } => Some(generation),
            _ => None,
        })
        .last();
    match asked {
        Some(generation) => model.reduce(ShellMessage::Inspect(InspectMessage::SearchFinished {
            generation,
            result: result.map(|rows| SearchPage {
                seed: None,
                total: rows.len(),
                rows,
                kind: None,
            }),
        })),
        None => eprintln!("Nana 搜索场景没有等到搜索请求：{text}"),
    }
}

/// 没有资源库时的搜索页。
///
/// 空库启动走完以后资源库列表是空的，再切到搜索面板。不写入仓库、查询、命中或时间。
/// 空状态：没有仓库时标题是「还没有可搜索的资源库」，
/// 说明是「先在资源库页面添加一个仓库，再执行跨仓库搜索。」，优先于「等待搜索条件」。
fn search_no_library_scene() -> ShellViewModel {
    let mut model = ShellViewModel::for_page(ShellPage::EmptyRepository);
    model.reduce(ShellMessage::SetWorkspacePanel(WorkspacePanel::Search));
    if !model.workspace.repositories.is_empty()
        || model.workspace.panel != WorkspacePanel::Search
        || !model.inspect.criteria.is_empty()
        || !model.inspect.results.is_empty()
    {
        eprintln!(
            "Nana 无资源库搜索场景状态不对：仓库 {} 个，面板 {:?}，条件 {:?}，结果 {} 条",
            model.workspace.repositories.len(),
            model.workspace.panel,
            model.inspect.criteria,
            model.inspect.results.len(),
        );
    }
    model
}

/// 在全部资源库里找「封面」，派发出去时领域服务没起来。
///
/// 失败原因来自服务没起来时交回的那一句，不写入命中，也不把失败说成没有匹配。没有失败结果时不编错误句子。
fn search_failed_scene() -> ShellViewModel {
    let mut model = search_page(false);
    let Some(error) = crate::dispatch::task_guard::failure_when_services_missing("搜索") else {
        eprintln!("Nana 搜索失败场景没有拿到服务未启动时的失败原因");
        return model;
    };
    search_everywhere(&mut model, "封面", Err(error));
    if model.inspect.search_error.is_empty() {
        eprintln!("Nana 搜索失败场景没有留下失败原因");
    }
    model
}

/// 在全部资源库里找，一条都没有：结果区写明没有匹配的文件。
fn search_empty_scene() -> ShellViewModel {
    let mut model = search_page(false);
    search_everywhere(&mut model, "不存在的文件", Ok(Vec::new()));
    model
}

fn red() -> Condition {
    Condition::field(fields::COLOR, "near", vec!["红色".to_string()])
}

/// 打开搜索框的面板、展开全部条件，并答好格式的统计。根目录里一张图片一份文档，认不出资源库类型。
fn open_filters(model: &mut ShellViewModel) {
    model.reduce(ShellMessage::Finder(FinderMessage::OpenMore));
    search::facets::settle(model);
    answer(model, &[(fields::EXTENSION, &[("pdf", 1), ("png", 1)])]);
}

/// 文件列表页。`tagged` 时用带标签的夹具，标签、颜色和形状经仓库摘要和根目录
/// 条目进来，更多条件的候选由它们算出。
fn search_page(tagged: bool) -> ShellViewModel {
    let base = if tagged {
        Base {
            entries: vec![
                dir("assets"),
                tagged_file(
                    "cover.png",
                    2_400_000,
                    &["封面", "参考"],
                    meta(&[("color", "红色"), ("shape", "横版")]),
                ),
                tagged_file(
                    "notes/page.pdf",
                    1_820,
                    &["文档"],
                    meta(&[("color", "#3fa796"), ("shape", "竖版")]),
                ),
            ],
            ..Base::default()
        }
    } else {
        Base::default()
    };
    base.model()
}

/// 搜索命中 cover.png：标签、颜色、形状和 4 星评分。
fn cover_hit(model: &ShellViewModel) -> SearchRow {
    let mut metadata = meta(&[("color", "红色"), ("shape", "横版")]);
    metadata.insert("rating".into(), Value::from(4));
    SearchRow {
        repo_id: REPO_ID.into(),
        asset_id: "cover.png".into(),
        path: "cover.png".into(),
        filename: "cover.png".into(),
        repo_name: model.repository_name.clone(),
        tags: vec!["封面".into(), "参考".into()],
        metadata,
        asset_kind: None,
        thumbnail_path: None,
    }
}

fn meta(pairs: &[(&str, &str)]) -> BTreeMap<String, Value> {
    pairs
        .iter()
        .map(|(key, value)| (key.to_string(), Value::String(value.to_string())))
        .collect()
}
