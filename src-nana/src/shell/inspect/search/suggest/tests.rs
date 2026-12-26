//! 建议的测试：对字的位置、排序、数量什么时候写、颜色名和文件夹。

use super::super::AssetFacet;
use super::*;
use crate::backend::services::repository::Condition;
use crate::shell::acceptance_scene;

/// 三个标签，两个文件夹，默认一个资源库。
fn model(typed: &str) -> ShellViewModel {
    let mut model = acceptance_scene("live-files-plain");
    let search = &mut model.inspect.search_ui;
    search.facets_repo = model.workspace.active_repo_id.clone();
    let asset = |path: &str, tags: &[&str]| AssetFacet {
        path: path.into(),
        tags: tags.iter().map(|tag| tag.to_string()).collect(),
    };
    search.facets = vec![
        asset("角色/a.png", &["人物", "路人"]),
        asset("角色/b.png", &["人物"]),
        asset("c.png", &["路人", "路人甲"]),
        asset("d.png", &["路人", "Cover"]),
    ];
    search.finder.text = typed.into();
    let folder = |path: &str, children| SidebarFolder {
        children,
        ..SidebarFolder {
            path: path.into(),
            label: path.rsplit('/').next().unwrap_or_default().into(),
            ..model.sidebar.folders.first().expect("文件夹").clone()
        }
    };
    model.sidebar.folders = vec![folder("图片", vec![folder("图片/人像", Vec::new())])];
    model.sidebar.folder_counts.insert("图片/人像".into(), 7);
    model
}

fn names(model: &ShellViewModel) -> Vec<(String, Option<usize>)> {
    list(model)
        .into_iter()
        .map(|item| {
            (
                format!("{}{}{}", item.before, item.hit, item.after),
                item.count,
            )
        })
        .collect()
}

#[test]
fn matches_are_found_without_case_and_on_letter_boundaries() {
    assert_eq!(locate("Cover", "ov"), Some((1, 3)));
    assert_eq!(locate("角色与人物", " 人 "), Some((9, 12)));
    assert_eq!(locate("ABC", "abcd"), None);
    assert_eq!(locate("任意", ""), None);
    // 小写以后变成两个字符的字不切开。
    assert_eq!(locate("İx", "x"), Some((2, 3)));
}

/// 开头对上的标签在前，其余按用得多少；后面依次是文件夹和照原文找。
#[test]
fn tags_come_first_then_folders_then_the_words_themselves() {
    let mut model = model("人");
    assert_eq!(
        names(&model),
        [
            ("人物".into(), Some(2)),
            ("路人".into(), Some(3)),
            ("路人甲".into(), Some(1)),
            ("人像".into(), Some(7)),
            ("名字和信息里有「人」".into(), None),
        ]
    );
    model.inspect.search_ui.finder.count = Some(31);
    model.inspect.criteria.items = vec![Condition::field("tags", "is", vec!["人物"])];
    assert_eq!(
        names(&model),
        [
            ("路人".into(), None),
            ("路人甲".into(), None),
            ("人像".into(), None),
            ("名字和信息里有「人」".into(), Some(31)),
        ],
        "选过的不再列；有条件时本地数的数量不写"
    );
}

/// 标签数量跟着筛选范围；还没打字时列常用的几个。
#[test]
fn counts_follow_the_folder_and_common_tags_show_before_typing() {
    let mut model = model("");
    assert_eq!(names(&model)[0], ("路人".into(), Some(3)));
    model.inspect.search_ui.filter.scope.path = "角色".into();
    assert_eq!(
        names(&model),
        [("人物".into(), Some(2)), ("路人".into(), Some(1))]
    );
}

#[test]
fn a_color_is_offered_only_by_its_own_name() {
    for typed in ["红", "红色", "粉"] {
        assert!(
            matches!(list(&model(typed))[0].pick, Pick::Color(_)),
            "{typed}"
        );
    }
    assert!(
        !list(&model("红叶"))
            .iter()
            .any(|item| matches!(item.pick, Pick::Color(_)))
    );
}

/// 别的资源库只在有好几个资源库、又没有别的条件时才给。
#[test]
fn everywhere_needs_several_repositories_and_no_conditions() {
    let mut model = model("海");
    let has = |model: &ShellViewModel| list(model).iter().any(|item| item.pick == Pick::Everywhere);
    assert!(!has(&model));
    let mut other = model.workspace.repositories[0].clone();
    other.repo_id = "other".into();
    model.workspace.repositories.push(other);
    assert!(has(&model));
    model.inspect.criteria.items = vec![Condition::field("media.color", "near", vec!["红色"])];
    assert!(!has(&model));
}
