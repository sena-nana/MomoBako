//! 混放验收里字体的那一半：同一族分在两个文件里，旁边还有一个坏文件。

use std::fs;
use std::path::Path;

use super::{Library, library_kind, names};
use crate::backend::services::repository::{
    EntryScope, FacetRequest, FileReadRequest, GroupRequest, SmartFolderFilter,
};
use crate::shell::font_page::LoadedFont;

const FOLDER: &str = "字体";
/// 同一族的两款。
const FACES: [&str; 2] = ["字体/一.ttf", "字体/二.ttf"];
const BROKEN: &str = "字体/坏的.ttf";

/// 界面自带的字体，第二份把名字里的 Regular 换成一样长的 Display。
pub(super) fn write_samples(root: &Path) {
    let folder = root.join(FOLDER);
    fs::create_dir_all(&folder).expect("建文件夹");
    let [bytes] = nana_ui_core::fonts::ui_font_sources();
    fs::write(root.join(FACES[0]), bytes).expect("写字体");
    let wide = |word: &str| {
        word.encode_utf16()
            .flat_map(u16::to_be_bytes)
            .collect::<Vec<_>>()
    };
    let (regular, display) = (wide("Regular"), wide("Display"));
    let mut second = bytes.to_vec();
    let mut at = 0;
    while let Some(found) = second[at..]
        .windows(regular.len())
        .position(|part| part == regular)
    {
        at += found;
        second[at..at + regular.len()].copy_from_slice(&display);
    }
    fs::write(root.join(FACES[1]), second).expect("写第二款");
    fs::write(root.join(BROKEN), b"not a font").expect("写坏文件");
}

pub(super) fn check(library: &Library) {
    let query = &library.services.repository_query;
    let repo_id = library.repo_id.clone();
    let listed = library.entries(FOLDER);

    // 1 识别：都算字体，同一族成一组。
    for path in FACES.iter().chain([&BROKEN]) {
        assert_eq!(listed[*path].asset_kind.as_deref(), Some("font"), "{path}");
    }
    let id = listed[FACES[0]].asset_id.clone().expect("素材编号");
    let set = query.list_group_members(repo_id.clone(), id);
    let set = set.expect("读一组").expect("成一族");
    assert_eq!(set.members.len(), 2);
    let family = set.group.title;

    // 2 缩略图：样张，浅底上有深色的字；坏的没有。
    for path in FACES {
        let made = library.thumbnail(path);
        let made = made.unwrap_or_else(|| panic!("{path} 没有缩略图"));
        let sample = image::open(made).expect("读得出").to_luma8();
        let dark = sample.pixels().filter(|dot| dot.0[0] < 90).count();
        let light = sample.pixels().filter(|dot| dot.0[0] > 220).count();
        assert!(dark > 200 && light > dark, "{path} {dark} {light}");
    }
    assert!(library.thumbnail(BROKEN).is_none());

    // 3 信息：放进来就有。
    let metadata = &listed[FACES[0]].metadata;
    assert_eq!(metadata["family"], family.as_str());
    // 用 fonttools 数出来的。
    assert_eq!(metadata["glyphCoverage"], 8_329);
    assert_eq!(metadata["variable"], true);
    assert_eq!(listed[FACES[1]].metadata["style"], "Display");

    // 4 视图和筛选：用 `library-font` 清单里声明的那些。
    let declared = library_kind("library-font");
    let scope = || EntryScope {
        repo_id: repo_id.clone(),
        filter: SmartFolderFilter {
            asset_kinds: Some(vec!["font".into()]),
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
    let groups = found.expect("字族视图").groups;
    assert!(groups.iter().any(|group| group.label == family));
    let facets = query
        .load_facets(FacetRequest {
            scope: scope(),
            fields: names(&declared["facets"]),
            limit: None,
        })
        .expect("筛选项");
    for key in ["family", "weight", "scripts", "variable"] {
        let facet = facets.facets.iter().find(|facet| facet.key == key);
        assert!(facet.is_some_and(|facet| !facet.values.is_empty()), "{key}");
    }

    // 5 预览：打开、登记给界面、列得出收了哪些字；坏的说明原因。
    let open = |path: &str| {
        let request = FileReadRequest {
            repo_id: repo_id.clone(),
            path: path.into(),
        };
        query.open_font(request, false)
    };
    let font = open(FACES[0]).expect("打开");
    let sets = font.faces[0].sets.iter().map(|set| set.title.as_str());
    assert!(sets.into_iter().any(|title| title == "汉字"));
    LoadedFont::register(font).expect("界面用得上");
    let reason = open(BROKEN).expect_err("坏的打不开");
    assert!(!reason.is_empty());
    // 6 进度不适用。
}
