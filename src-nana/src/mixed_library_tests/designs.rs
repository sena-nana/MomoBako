//! 混放验收里设计稿的那一半：同一张海报的两稿 PSD、两块画板的 AI，还有一个坏的。

use std::fs;
use std::path::Path;

use super::{FIXTURES, Library, library_kind, names};
use crate::backend::services::mutsuki_host::DesignPart;
use crate::backend::services::repository::{
    EntryScope, FacetRequest, FileReadRequest, GroupRequest, SmartFolderFilter,
};

const FOLDER: &str = "设计稿";
const DRAFTS: [&str; 2] = ["设计稿/夏日主视觉 v1.psd", "设计稿/夏日主视觉 v2.psd"];
const WRAP: &str = "设计稿/包装展开图.ai";
const BROKEN: &str = "设计稿/坏的.psd";

pub(super) fn write_samples(root: &Path) {
    fs::create_dir_all(root.join(FOLDER)).expect("建文件夹");
    for path in DRAFTS {
        fs::copy(format!("{FIXTURES}/poster.psd"), root.join(path)).expect("放 PSD");
    }
    fs::copy(format!("{FIXTURES}/wrap.ai"), root.join(WRAP)).expect("放 AI");
    fs::write(root.join(BROKEN), b"8BPS broken").expect("写坏的");
}

pub(super) fn check(library: &Library) {
    let Library { repo_id, .. } = library;
    let query = &library.services.repository_query;

    // 1 识别；两稿合成一组。
    let listed = library.entries(FOLDER);
    for path in DRAFTS.into_iter().chain([WRAP, BROKEN]) {
        assert_eq!(listed[path].asset_kind.as_deref(), Some("design"), "{path}");
    }
    let group = listed[DRAFTS[1]].asset_group.as_ref().expect("成一组");
    assert_eq!((group.title.as_str(), group.count), ("夏日主视觉", 2));

    // 2 缩略图；坏的没有。
    let shown = |path: &str| {
        let made = library.thumbnail(path);
        let made = made.unwrap_or_else(|| panic!("{path} 没有缩略图"));
        image::open(made).expect("读得出").to_rgb8()
    };
    let poster = shown(DRAFTS[0]);
    let sun = poster
        .get_pixel(poster.width() / 2, poster.height() * 2 / 5)
        .0;
    assert!(sun[0] > 150 && sun[2] < 90, "落日是橙红的：{sun:?}");
    shown(WRAP);
    assert!(library.thumbnail(BROKEN).is_none());

    // 3 信息：放进来就有。
    let poster = &listed[DRAFTS[0]].metadata;
    assert_eq!(
        (&poster["width"], &poster["height"]),
        (&120.into(), &150.into())
    );
    assert_eq!(poster["colorMode"], "RGB");
    assert_eq!(listed[WRAP].metadata["artboards"], 2);
    assert!(!listed[BROKEN].metadata.contains_key("width"));

    // 4 视图和筛选：用 `library-design` 清单里声明的那些。
    let declared = library_kind("library-design");
    let scope = || EntryScope {
        repo_id: repo_id.clone(),
        filter: SmartFolderFilter {
            asset_kinds: Some(vec!["design".into()]),
            ..Default::default()
        },
        extensions: None,
    };
    let views = declared["views"].as_array().expect("声明的视图");
    let found = query.load_groups(GroupRequest {
        scope: scope(),
        group_by: names(&views[0]["groupBy"]),
        subtitle: names(&views[0]["subtitle"]),
        ..Default::default()
    });
    assert!(!found.expect("软件视图").groups.is_empty());
    let facets = query.load_facets(FacetRequest {
        scope: scope(),
        fields: names(&declared["facets"]),
        limit: None,
    });
    let facets = facets.expect("筛选项").facets;
    for key in ["format", "colorMode"] {
        let facet = facets.iter().find(|facet| facet.key == key);
        assert!(facet.is_some_and(|facet| !facet.values.is_empty()), "{key}");
    }

    // 5 预览：整张、单独一层、单独一块画板；坏的说明原因。
    let request = |path: &str| FileReadRequest {
        repo_id: repo_id.clone(),
        path: path.into(),
    };
    let draw = |path: &str, part: DesignPart| {
        let drawn = query.draw_design(request(path), &part, 400);
        drawn.unwrap_or_else(|error| panic!("{path}：{error}"))
    };
    let poster = query.open_design(request(DRAFTS[1]), false).expect("打开");
    let layers = poster.layers.iter().map(|layer| layer.name.as_str());
    assert_eq!(layers.collect::<Vec<_>>(), ["海", "落日"], "从上到下");
    draw(DRAFTS[1], DesignPart::Whole);
    draw(DRAFTS[1], DesignPart::Layer(poster.layers[0].id.clone()));
    let wrap = query.open_design(request(WRAP), false).expect("打开");
    assert_eq!(wrap.boards.len(), 2);
    draw(WRAP, DesignPart::Board(1));
    let reason = query.open_design(request(BROKEN), false);
    assert!(!reason.expect_err("坏的打不开").is_empty());
    // 6 进度不适用。
}
