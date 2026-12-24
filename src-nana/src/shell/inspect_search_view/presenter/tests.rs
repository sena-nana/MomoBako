//! 搜索展示数据测试：候选、色块、结果芯片、范围和摘要、库类型快捷方式。

use std::collections::BTreeMap;

use serde_json::Value;

use super::super::super::ShellViewModel;
use super::super::super::files::FileRow;
use super::super::super::inspect::{AssetFacet, SearchRow, SortDirection};
use super::super::super::inspect_shortcuts::SearchShortcut;
use super::super::super::library_kind::LibraryKind;
use super::super::super::workspace::WorkspaceRepository;
use super::*;

fn shell() -> ShellViewModel {
    let mut model = ShellViewModel::default();
    model.workspace.present_repository(WorkspaceRepository {
        repo_id: "repo".into(),
        name: "默认资源库".into(),
        path: "C:/repo".into(),
        status: "ready".into(),
        backend_plugin_id: "filesystem".into(),
        capabilities: vec!["write".into()],
        cache_required: false,
        cache_status: String::new(),
        cache_path: None,
        login_expired: false,
        logged_out: false,
    });
    model
}

fn meta(pairs: &[(&str, Value)]) -> BTreeMap<String, Value> {
    pairs
        .iter()
        .map(|(key, value)| (key.to_string(), value.clone()))
        .collect()
}

fn hit(filename: &str, tags: &[&str], metadata: BTreeMap<String, Value>) -> SearchRow {
    SearchRow {
        repo_id: "repo".into(),
        asset_id: filename.into(),
        path: filename.into(),
        filename: filename.into(),
        repo_name: "默认资源库".into(),
        tags: tags.iter().map(|tag| tag.to_string()).collect(),
        metadata,
        thumbnail_path: None,
    }
}

fn file(path: &str, metadata: BTreeMap<String, Value>) -> FileRow {
    FileRow {
        asset_kind: None,
        asset_group: None,
        protected_tip: String::new(),
        path: path.into(),
        name: path.into(),
        kind: "file".into(),
        asset_id: Some(path.into()),
        is_virtual: false,
        local_absolute_path: None,
        thumbnail_path: None,
        hardlink_state: None,
        extension: None,
        pixel_width: 0,
        pixel_height: 0,
        texture_ready: false,
        palette: Vec::new(),
        size_bytes: 0,
        size_label: String::new(),
        modified_at: String::new(),
        tags: Vec::new(),
        alias_paths: Vec::new(),
        thumbnail_custom: false,
        provider_id: None,
        provider_item_id: None,
        source_payload: None,
        metadata,
    }
}

#[test]
fn options_merge_snapshot_results_and_folder_metadata() {
    let mut model = shell();
    model.inspect.search_ui.facets_repo = Some("repo".into());
    model.inspect.search_ui.facets = vec![
        AssetFacet {
            tags: vec!["封面".into(), " 参考 ".into()],
        },
        AssetFacet {
            tags: vec!["文档".into()],
        },
        AssetFacet { tags: Vec::new() },
    ];
    model.inspect.results = vec![hit(
        "clip.MP4",
        &["参考", "动画"],
        meta(&[("color", Value::from("红色")), ("shape", Value::from(3))]),
    )];
    model.files.rows = vec![
        file(
            "cover.png",
            meta(&[
                ("color", Value::from("#3fa796")),
                ("shape", Value::from("横版")),
            ]),
        ),
        file("page.pdf", meta(&[("color", Value::from(true))])),
    ];
    let options = filter_options(&model);
    // Windows 用系统 ICU 按拼音排；没有 ICU 的平台退回近似规则，汉字按码位。
    let tags: &[&str] = if cfg!(windows) {
        &["参考", "动画", "封面", "文档"]
    } else {
        &["动画", "参考", "封面", "文档"]
    };
    assert_eq!(options.tags, tags);
    assert_eq!(
        options.colors,
        ["#3fa796", "红色", "true"],
        "zh 排序：符号、汉字、拉丁字母"
    );
    assert_eq!(options.shapes, ["3", "横版"]);

    model.inspect.search_ui.facets_repo = Some("other".into());
    let options = filter_options(&model);
    assert_eq!(
        options.tags,
        unique_sorted(vec!["参考".into(), "动画".into()]),
        "别的仓库的摘要不参与候选"
    );
}

#[test]
fn selected_values_stay_in_the_options_so_they_can_be_removed() {
    let mut model = shell();
    model.inspect.filters.colors = vec!["青色".into()];
    model.inspect.filters.tags = vec!["待整理".into()];
    let options = filter_options(&model);
    assert_eq!(options.colors, ["青色"], "手动添加的颜色有芯片");
    assert_eq!(options.tags, ["待整理"], "已选标签即使数据里没有也显示");
    assert!(options.shapes.is_empty());
}

#[test]
fn kinds_follow_the_library_and_keep_a_selected_one() {
    let mut model = shell();
    let plugin = |id: &str, extension: &str, enabled: bool| {
        serde_json::from_value(serde_json::json!({
            "pluginId": format!("test.{id}"), "name": id, "version": "1", "kind": "library-kind", "description": "",
            "capabilities": [], "sdk": "", "entry": null, "source": "official", "runtime": "",
            "permissions": [], "compat": { "sdkVersion": "1" }, "status": "",
            "enabled": enabled, "contributes": { "libraryKind": {
                "id": id, "label": format!("类型{id}"), "match": [{ "extensions": [extension] }],
            }},
        }))
        .expect("清单")
    };
    model.admin.plugins = vec![
        plugin("b", "mp3", true),
        plugin("a", "png", true),
        plugin("c", "zip", true),
        plugin("d", "png", false),
    ];
    model.inspect.results = vec![
        hit("clip.PNG", &[], meta(&[])),
        hit("song.mp3", &[], meta(&[])),
    ];
    model.inspect.filters.asset_kinds = vec!["d".into()];
    let labels: Vec<_> = filter_options(&model)
        .kinds
        .into_iter()
        .map(|kind| kind.label)
        .collect();
    assert_eq!(
        labels,
        ["类型b", "类型a", "d"],
        "没出现的类型不列，选中的留着"
    );
    assert_eq!(model.inspect.active_filter_count(), 1);
}

#[test]
fn swatches_take_hex_then_known_names_then_the_accent() {
    assert_eq!(
        swatch_color("#3FA796"),
        SwatchColor::Rgb([0x3f, 0xa7, 0x96])
    );
    assert_eq!(
        swatch_color(" #e05252 "),
        SwatchColor::Rgb([0xe0, 0x52, 0x52])
    );
    assert_eq!(swatch_color("红色"), SwatchColor::Rgb([0xe0, 0x52, 0x52]));
    assert_eq!(swatch_color("Grey"), SwatchColor::Rgb([0x8c, 0x92, 0x99]));
    assert_eq!(
        swatch_color("#abc"),
        SwatchColor::Accent,
        "三位色值不是 #RRGGBB"
    );
    assert_eq!(swatch_color("青色"), SwatchColor::Accent);
}

#[test]
fn result_context_lists_format_tags_color_shape_and_rating() {
    let row = hit(
        "cover.PNG",
        &["封面", "参考", "海报", "多余"],
        meta(&[
            ("color", Value::from("红色")),
            ("shape", Value::from("横版")),
            ("rating", Value::from(4)),
        ]),
    );
    assert_eq!(
        result_context(&row),
        ["png", "封面", "参考", "海报", "红色", "横版", "4 星"]
    );
    let half = hit("notes", &[], meta(&[("rating", Value::from(4.5))]));
    assert_eq!(result_context(&half), ["文件", "4.5 星"]);
    let text_rating = hit(
        "a.txt",
        &[],
        meta(&[("rating", Value::from("5")), ("color", Value::Null)]),
    );
    assert_eq!(
        result_context(&text_rating),
        ["txt"],
        "字符串评分和空颜色不显示"
    );
    let zero = hit("a.txt", &[], meta(&[("rating", Value::from(0))]));
    assert_eq!(result_context(&zero), ["txt"]);
}

/// 只有查询时搜全部资源库；有筛选时只在当前文件夹里，筛选栏开着就不再写一遍范围。
#[test]
fn summary_names_the_scope_and_the_query() {
    let mut model = shell();
    assert_eq!(summary(&model), "");
    model.inspect.query = "封面".into();
    assert_eq!(summary(&model), "全部资源库 · 查询「封面」");
    model.inspect.filters.tags = vec!["参考".into()];
    assert_eq!(summary(&model), "在「默认资源库」里筛选 · 查询「封面」");
    model.inspect.search_ui.filter.scope.path = "图片/海报".into();
    assert_eq!(summary(&model), "在「海报」里筛选 · 查询「封面」");
    model.inspect.filter_bar_open = true;
    assert_eq!(summary(&model), "查询「封面」");
    model.inspect.query = "  ".into();
    assert_eq!(summary(&model), "");
}

/// 音乐结果按「首」数，并带上有值的前两个字段和时长；混进别的文件就按「个文件」数。
#[test]
fn audio_results_are_counted_and_described_as_songs() {
    let mut model = shell();
    model.inspect.search_ui.filter.kinds = vec![LibraryKind {
        id: "audio".into(),
        extensions: vec!["flac".into()],
        views: Vec::new(),
        facets: ["artist", "album", "genre", "year"]
            .map(String::from)
            .to_vec(),
    }];
    assert_eq!(result_title(&model), "搜索结果", "还没搜");
    model.inspect.results = vec![
        hit(
            "a.flac",
            &[],
            meta(&[
                ("artist", Value::from(vec!["林间", "北纬"])),
                ("year", Value::from(2024)),
                ("durationMs", Value::from(222_000)),
            ]),
        ),
        hit("b.flac", &[], meta(&[("genre", Value::from("民谣"))])),
    ];
    assert_eq!(result_title(&model), "2 首");
    let fields = result_fields(&model);
    assert_eq!(fields, ["artist", "genre", "durationMs"]);
    let row = &model.inspect.results[0];
    assert_eq!(result_field(row, "artist"), "林间、北纬");
    assert_eq!(result_field(row, "durationMs"), "3:42");
    assert_eq!(result_field(row, "genre"), "");
    model.inspect.results.push(hit("c.txt", &[], meta(&[])));
    assert_eq!(result_title(&model), "3 个文件");
}

/// 还没有条件时等条件；带条件的搜索跑完没有命中时按页头的范围写明哪里没有；搜索失败时只留错误行。
#[test]
fn empty_result_tells_waiting_from_no_match_and_names_the_scope() {
    let mut model = shell();
    assert_eq!(
        empty_result(&model),
        Some((
            "等待搜索条件",
            "输入关键词、标签或评分条件后，这里会展示结果。".to_string()
        ))
    );
    model.inspect.query = "封面".into();
    model.inspect.searched = true;
    assert_eq!(
        empty_result(&model),
        Some((
            "没有匹配的文件",
            "全部资源库里没有符合当前条件的文件。调整关键词、标签或评分条件后再试。".to_string()
        ))
    );
    model.inspect.filters.tags = vec!["参考".into()];
    assert_eq!(
        empty_result(&model),
        Some((
            "没有匹配的文件",
            "「默认资源库」里没有符合当前条件的文件。调整关键词、标签或评分条件后再试。"
                .to_string()
        ))
    );
    model.inspect.search_error = "搜索失败：索引损坏".into();
    assert_eq!(empty_result(&model), None, "失败不说成没有命中");
}

#[test]
fn shortcuts_show_only_when_entries_or_results_belong_to_the_library() {
    let mut model = shell();
    model.inspect.shortcuts = vec![SearchShortcut {
        id: "works".into(),
        label: "ASMR 作品".into(),
        metadata: "libraryKind=asmr".into(),
        sort_field: "metadata.workId".into(),
        sort_direction: SortDirection::Asc,
        library_kind: "asmr".into(),
        plugin_id: "momobako.library.asmr".into(),
    }];
    model.files.rows = vec![file("cover.png", BTreeMap::new())];
    assert!(active_shortcuts(&model).is_empty());
    model.inspect.results = vec![hit(
        "voice.mp3",
        &[],
        meta(&[("workId", Value::from("RJ01"))]),
    )];
    assert_eq!(active_shortcuts(&model).len(), 1);
    model.inspect.results.clear();
    model.files.rows = vec![file(
        "voice.mp3",
        meta(&[("libraryKind", Value::from("asmr"))]),
    )];
    assert_eq!(active_shortcuts(&model).len(), 1);
}
