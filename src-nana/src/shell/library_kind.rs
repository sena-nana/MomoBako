//! 文件夹是哪一种资源库，以及这种资源库声明的视图和筛选字段。
//!
//! 资源库类型插件在 `contributes.libraryKind` 里写 `match`、`views` 和 `facets`
//! （见 `docs/api-design.md`）。这里只读清单和统计结果，不碰状态，视图标签和更多条件共用。

use serde_json::Value;

use crate::backend::services::repository::{Facet, PluginManifest, SearchSort};

/// 目录排序请求里自带的字段，不加 `metadata.` 前缀。
const BUILTIN_SORTS: &[&str] = &["name", "modifiedAt", "sizeBytes", "extension"];

/// 清单没有声明时用的量词。
pub(super) const DEFAULT_UNIT: &str = "个";

/// 一个视图怎么排版。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum ViewLayout {
    /// 一组一张封面卡片。
    Cards,
    /// 按月分段、等高排的图片。
    Timeline,
    /// 普通文件列表。
    #[default]
    List,
}

/// 插件声明的一个视图。
#[derive(Clone, Debug, PartialEq)]
pub(super) struct LibraryView {
    pub id: String,
    pub label: String,
    pub group_by: Vec<String>,
    /// 组名取哪个字段，空着时是第一个分组字段。
    pub title: Option<String>,
    /// 数组的时候数字后面写什么：`张专辑`。空着时写「个」和第一个分组字段的名字。
    pub unit: Option<String>,
    pub subtitle: Vec<String>,
    /// 组的顺序；没有分组时是文件的顺序。
    pub sort: Option<SearchSort>,
    /// 组里文件的顺序，已经是目录排序的写法。
    pub item_sort: Vec<SearchSort>,
    /// 只列没有 `group_by` 第一个字段的文件。
    pub missing: bool,
    pub layout: ViewLayout,
}

/// 一种资源库。
#[derive(Clone, Debug, PartialEq)]
pub(super) struct LibraryKind {
    pub id: String,
    /// 数文件用的量词：`首`、`张`。
    pub unit: String,
    /// 小写扩展名，没声明时为空。
    pub extensions: Vec<String>,
    pub views: Vec<LibraryView>,
    pub facets: Vec<String>,
    /// 给同组的文件连续编号的字段：`episodeNumber`。没有声明 `group.unit` 的类型不编号。
    pub number: Option<String>,
}

/// 启用的插件声明的全部资源库类型。清单写错的视图跳过并记日志。
pub(super) fn library_kinds(plugins: &[PluginManifest]) -> Vec<LibraryKind> {
    plugins
        .iter()
        .filter(|plugin| plugin.enabled)
        .filter_map(|plugin| parse_kind(plugin.contributes.get("libraryKind")?))
        .collect()
}

/// 按文件夹里（连同子文件夹）的统计认类型。
///
/// 文件自己写明的 `libraryKind` 优先，取最多的那种；否则看扩展名，哪种类型的文件最多、而且
/// 过了各种类型文件总数的一半，就是哪种。两份统计各是 `libraryKind` 和 `extension` 的分面。
pub(super) fn recognize<'a>(
    kinds: &'a [LibraryKind],
    stated: Option<&Facet>,
    extensions: Option<&Facet>,
) -> Option<&'a LibraryKind> {
    let named = stated
        .into_iter()
        .flat_map(|facet| &facet.values)
        .find_map(|value| kinds.iter().find(|kind| kind.id == value.value));
    if named.is_some() {
        return named;
    }
    let extensions = extensions?;
    let counted = kinds
        .iter()
        .map(|kind| {
            let count = extensions
                .values
                .iter()
                .filter(|value| kind.extensions.contains(&value.value.to_lowercase()))
                .map(|value| value.count)
                .sum::<usize>();
            (kind, count)
        })
        .collect::<Vec<_>>();
    let total = counted.iter().map(|(_, count)| count).sum::<usize>();
    counted
        .into_iter()
        .find(|(_, count)| count * 2 > total)
        .map(|(kind, _)| kind)
}

fn parse_kind(kind: &Value) -> Option<LibraryKind> {
    let id = text(kind, "id")?;
    let views = kind
        .get("views")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|view| {
            let parsed = parse_view(view);
            if parsed.is_none() {
                eprintln!("Nana 资源库类型 {id} 的视图写法不对，跳过：{view}");
            }
            parsed
        })
        .collect();
    Some(LibraryKind {
        unit: text(kind, "unit").unwrap_or_else(|| DEFAULT_UNIT.into()),
        extensions: match_extensions(kind),
        views,
        facets: texts(kind, "facets"),
        number: kind
            .get("group")
            .filter(|group| text(group, "unit").is_some())
            .and_then(|group| texts(group, "order").into_iter().next()),
        id,
    })
}

/// 光看扩展名就归这种类型的那些，小写。`match` 里还要看字段的规则不算，扩展名本身说明不了什么。
pub(super) fn match_extensions(kind: &Value) -> Vec<String> {
    kind.get("match")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|rule| rule.get("fields").is_none())
        .flat_map(|rule| texts(rule, "extensions"))
        .map(|extension| extension.to_lowercase())
        .collect()
}

/// 分组和「缺信息」视图没有 `groupBy` 就没有意义，算写错。
fn parse_view(view: &Value) -> Option<LibraryView> {
    let layout = match view.get("layout").and_then(Value::as_str) {
        Some("cards") => ViewLayout::Cards,
        Some("timeline") => ViewLayout::Timeline,
        Some("list") | None => ViewLayout::List,
        Some(_) => return None,
    };
    let group_by = texts(view, "groupBy");
    let missing = view
        .get("missing")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if group_by.is_empty() && (missing || layout != ViewLayout::List) {
        return None;
    }
    let sort = view.get("sort").and_then(|sort| {
        Some(SearchSort {
            field: text(sort, "field")?,
            direction: text(sort, "direction").unwrap_or_else(|| "asc".into()),
        })
    });
    Some(LibraryView {
        id: text(view, "id")?,
        label: text(view, "label")?,
        group_by,
        title: text(view, "title"),
        unit: text(view, "unit"),
        subtitle: texts(view, "subtitle"),
        sort,
        item_sort: texts(view, "itemSort")
            .iter()
            .map(|field| entry_sort(field, "asc"))
            .collect(),
        missing,
        layout,
    })
}

/// 清单里的字段名换成目录排序的写法。
pub(super) fn entry_sort(field: &str, direction: &str) -> SearchSort {
    let field = if BUILTIN_SORTS.contains(&field) || field.starts_with("metadata.") {
        field.to_string()
    } else {
        format!("metadata.{field}")
    };
    SearchSort {
        field,
        direction: direction.into(),
    }
}

fn text(value: &Value, key: &str) -> Option<String> {
    let text = value.get(key)?.as_str()?.trim();
    (!text.is_empty()).then(|| text.to_string())
}

fn texts(value: &Value, key: &str) -> Vec<String> {
    value
        .get(key)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::services::repository::FacetValue;

    fn facet(key: &str, values: &[(&str, usize)]) -> Facet {
        Facet {
            key: key.into(),
            values: values
                .iter()
                .map(|(value, count)| FacetValue {
                    value: (*value).into(),
                    count: *count,
                })
                .collect(),
            distinct: values.len(),
            missing: 0,
        }
    }

    /// 仓库里自带的清单，视图都读得出来。
    fn bundled() -> Vec<LibraryKind> {
        ["library-audio", "library-image", "library-asmr"]
            .iter()
            .map(|name| {
                let path = format!(
                    "{}/../External/Plugins/{name}/manifest.json",
                    env!("CARGO_MANIFEST_DIR")
                );
                let manifest: Value =
                    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
                parse_kind(&manifest["contributes"]["libraryKind"]).unwrap()
            })
            .collect()
    }

    #[test]
    fn bundled_views_are_read() {
        let kinds = bundled();
        let labels = |kind: &LibraryKind| {
            kind.views
                .iter()
                .map(|view| view.label.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(labels(&kinds[0]), ["专辑", "艺术家", "最近", "缺信息"]);
        assert_eq!(labels(&kinds[1]), ["时间线", "相机", "缺信息"]);
        let units = |at: usize| (kinds[at].unit.as_str(), kinds[at].views[0].unit.as_deref());
        assert_eq!(units(0), ("首", Some("张专辑")));
        assert_eq!(units(1), ("张", None));
        assert_eq!(units(2), (DEFAULT_UNIT, Some("部作品")));
        assert_eq!(kinds[1].views[0].layout, ViewLayout::Timeline);
        assert_eq!(
            kinds[0].views[0].item_sort[0].field, "metadata.discNumber",
            "组内排序换成目录排序的写法"
        );
        assert_eq!(kinds[0].views[2].sort.as_ref().unwrap().field, "modifiedAt");
    }

    #[test]
    fn stated_kind_wins_over_extensions() {
        let kinds = bundled();
        let stated = facet("libraryKind", &[("asmr", 1)]);
        let files = facet("extension", &[("flac", 40)]);
        let found = recognize(&kinds, Some(&stated), Some(&files)).unwrap();
        assert_eq!(found.id, "asmr");
    }

    #[test]
    fn a_mixed_folder_has_no_kind() {
        let kinds = bundled();
        let id = |values: &[(&str, usize)]| {
            recognize(&kinds, None, Some(&facet("extension", values))).map(|kind| kind.id.clone())
        };
        assert_eq!(
            id(&[("FLAC", 9), ("jpg", 2), ("txt", 90)]).unwrap(),
            "audio"
        );
        assert_eq!(id(&[("flac", 5), ("jpg", 5)]), None);
        assert_eq!(id(&[("txt", 3)]), None);
        assert_eq!(id(&[]), None);
    }

    #[test]
    fn a_grouped_view_without_a_field_is_skipped() {
        let kind = serde_json::json!({
            "id": "x",
            "views": [{ "id": "a", "label": "甲", "layout": "cards" }, "专辑"]
        });
        assert!(parse_kind(&kind).unwrap().views.is_empty());
    }
}
