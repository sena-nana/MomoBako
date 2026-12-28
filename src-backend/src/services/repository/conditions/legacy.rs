//! 旧筛选转成条件树。旧写法只在这里认：升级数据库、读来源里存的旧状态时用。
//!
//! 转换前后列出来的东西要一样。只有以前因为错误筛不出或没起作用的例外，列在 `docs/api-design.md`。

use super::super::search_engine::color_family;
use super::*;

/// 以前平铺的筛选字段。
#[derive(Debug, Deserialize, Clone, Default)]
#[serde(rename_all = "camelCase", default)]
pub(in super::super) struct LegacyFilter {
    pub(super) query: Option<String>,
    pub(super) path_prefix: Option<String>,
    pub(super) exclude_query: Option<String>,
    pub(super) exclude_path_prefixes: Option<Vec<String>>,
    pub(super) tags: Option<Vec<String>>,
    pub(super) formats: Option<Vec<String>>,
    pub(super) asset_kinds: Option<Vec<String>>,
    pub(super) colors: Option<Vec<String>>,
    pub(super) shapes: Option<Vec<String>>,
    pub(super) metadata_filters: Option<Vec<LegacyText>>,
    pub(super) exclude_tags: Option<Vec<String>>,
    pub(super) exclude_formats: Option<Vec<String>>,
    pub(super) exclude_asset_kinds: Option<Vec<String>>,
    pub(super) exclude_metadata_filters: Option<Vec<LegacyText>>,
    pub(super) exclude_number_filters: Option<Vec<LegacyNumber>>,
    pub(super) exclude_date_filters: Option<Vec<LegacyDate>>,
    pub(super) number_filters: Option<Vec<LegacyNumber>>,
    pub(super) date_filters: Option<Vec<LegacyDate>>,
    pub(super) min_rating: Option<f64>,
    pub(super) match_mode: Option<String>,
    pub(super) sort: Option<SearchSort>,
    pub(super) limit: Option<usize>,
    pub(super) facet_filters: Option<Vec<LegacyFacet>>,
}

#[derive(Debug, Deserialize, Clone)]
pub(in super::super) struct LegacyText {
    key: String,
    value: String,
}

#[derive(Debug, Deserialize, Clone)]
pub(in super::super) struct LegacyNumber {
    key: String,
    min: Option<f64>,
    max: Option<f64>,
}

#[derive(Debug, Deserialize, Clone)]
pub(in super::super) struct LegacyDate {
    key: String,
    from: Option<String>,
    to: Option<String>,
}

#[derive(Debug, Deserialize, Clone)]
pub(in super::super) struct LegacyFacet {
    key: String,
    values: Vec<String>,
}

impl LegacyFilter {
    /// 读一份存着的旧筛选。读不出来时原样留成认不出的条件：什么也不列，但内容不丢。
    pub(in super::super) fn read(text: &str) -> Result<Self, serde_json::Value> {
        serde_json::from_str(text).map_err(|error| {
            crate::app_log!(
                "warn",
                "repository.migration",
                "legacyFilterUnreadable",
                "旧智能文件夹的条件读不出来，转换后不会列出东西。",
                serde_json::json!({ "error": error.to_string(), "filter": text })
            );
            serde_json::from_str(text).unwrap_or_else(|_| serde_json::json!(text))
        })
    }
}

/// 一份旧筛选的转换结果，自己这一层的。
pub(in super::super) fn convert_filter(filter: &LegacyFilter) -> EntryQuery {
    let list = |values: &Option<Vec<String>>| filled(values.iter().flatten());
    let lines = |text: &Option<String>| filled(text.iter().flat_map(|text| text.lines()));
    let text = |term: String| Condition::field("asset.text", "contains", term);

    let mut wanted = Vec::new();
    let folders = lines(&filter.path_prefix);
    if !folders.is_empty() {
        // 几行文件夹要同时满足。
        wanted.push(together(folders.into_iter().map(within)));
    }
    let terms = lines(&filter.query);
    if !terms.is_empty() {
        wanted.push(together(terms.into_iter().map(text)));
    }
    wanted.extend(one_of("asset.extension", list(&filter.formats)));
    wanted.extend(one_of("asset.kind", list(&filter.asset_kinds)));
    let tags = list(&filter.tags);
    if !tags.is_empty() {
        wanted.push(together(
            tags.into_iter()
                .map(|tag| Condition::field("tags", "contains", tag)),
        ));
    }
    let mut texts = filter.metadata_filters.clone().unwrap_or_default();
    for (key, values) in [("color", &filter.colors), ("shape", &filter.shapes)] {
        texts.extend(list(values).into_iter().map(|value| LegacyText {
            key: key.to_string(),
            value,
        }));
    }
    let texts = convert_texts(&texts);
    if !texts.is_empty() {
        wanted.push(together(texts));
    }
    for ranges in [
        convert_numbers(&filter.number_filters),
        convert_dates(&filter.date_filters),
    ] {
        if !ranges.is_empty() {
            wanted.push(together(ranges));
        }
    }
    if let Some(rating) = filter.min_rating.filter(|rating| *rating > 0.0) {
        wanted.push(Condition::field("rating", "gte", rating));
    }

    let any = matches!(
        filter.match_mode.as_deref().map(str::trim).map(str::to_lowercase),
        Some(mode) if matches!(mode.as_str(), "or" | "any" | "some")
    );
    let mut condition = if any && wanted.len() > 1 {
        Condition::all([Condition::any(wanted)])
    } else {
        wanted
            .into_iter()
            .fold(Condition::default(), Condition::and)
    };
    for facet in filter.facet_filters.iter().flatten() {
        let values = filled(&facet.values);
        let key = match facet.key.trim() {
            "extension" => "asset.extension",
            key => key,
        };
        if !key.is_empty() && !values.is_empty() {
            condition = condition.and(Condition::field(key, "is", values));
        }
    }

    let mut unwanted = Vec::new();
    unwanted.extend(lines(&filter.exclude_query).into_iter().map(text));
    // 写成 `/` 或 `.` 的指不出文件夹，旧规则也不理它。
    unwanted.extend(
        list(&filter.exclude_path_prefixes)
            .into_iter()
            .filter(|folder| normalize_directory_path(folder).map_or(true, |path| !path.is_empty()))
            .map(within),
    );
    unwanted.extend(
        list(&filter.exclude_tags)
            .into_iter()
            .map(|tag| Condition::field("tags", "contains", tag)),
    );
    unwanted.extend(one_of("asset.extension", list(&filter.exclude_formats)));
    unwanted.extend(one_of("asset.kind", list(&filter.exclude_asset_kinds)));
    unwanted.extend(convert_texts(
        filter
            .exclude_metadata_filters
            .as_deref()
            .unwrap_or_default(),
    ));
    for ranges in [
        convert_numbers(&filter.exclude_number_filters),
        convert_dates(&filter.exclude_date_filters),
    ] {
        if !ranges.is_empty() {
            unwanted.push(together(ranges));
        }
    }
    if !unwanted.is_empty() {
        condition = condition.and(Condition::none(unwanted));
    }

    let mut query = EntryQuery::of(condition);
    query.sort = filter
        .sort
        .as_ref()
        .and_then(convert_sort)
        .into_iter()
        .collect();
    query.limit = filter.limit.filter(|limit| *limit > 0);
    query
}

/// 一个智能文件夹转换以前的样子。
pub(in super::super) struct LegacyFolder {
    pub(in super::super) id: String,
    pub(in super::super) parent_id: Option<String>,
    /// 读不出来的留着原文。
    pub(in super::super) filter: Result<LegacyFilter, serde_json::Value>,
}

/// 转换好的一个智能文件夹。
#[derive(Debug, Clone, Default)]
pub(in super::super) struct ConvertedFolder {
    pub(in super::super) query: EntryQuery,
    pub(in super::super) inherits: bool,
    /// 有父级，但为了结果不变写成了不继承。
    pub(in super::super) detached: bool,
}

/// 转换整棵树，次序和传入的一样。
///
/// 旧规则把父子的字段合到一起再算，同一个字段是「或」；新规则是先满足父、再满足子。两种规则会列出
/// 不同东西的，把合并好的完整条件写在它自己身上，不再继承，结果就不变。
pub(in super::super) fn convert_folders(folders: &[LegacyFolder]) -> Vec<ConvertedFolder> {
    let find = |id: &str| folders.iter().find(|folder| folder.id == id);
    let mut converted = Vec::new();
    for folder in folders {
        // 父级互相指着时走到重复的就停，和没有父级一样。
        let mut chain = vec![folder];
        while let Some(parent) = chain
            .last()
            .and_then(|last| find(last.parent_id.as_deref()?))
            .filter(|parent| !chain.iter().any(|seen| seen.id == parent.id))
        {
            chain.push(parent);
        }
        chain.reverse();
        let mut merged = LegacyFilter::default();
        let mut effective = Condition::default();
        let mut result = ConvertedFolder::default();
        let mut unreadable = false;
        for (depth, level) in chain.iter().enumerate() {
            let filter = match &level.filter {
                Ok(filter) => filter,
                Err(raw) => {
                    let unread = Condition::all([Condition::Unread(raw.clone())]);
                    unreadable = true;
                    result = ConvertedFolder {
                        query: EntryQuery::of(unread),
                        inherits: true,
                        detached: false,
                    };
                    continue;
                }
            };
            let own = convert_filter(filter);
            if unreadable {
                // 上面有一级读不出来，什么都不列；断开继承会多列出它本该挡住的。
                result = ConvertedFolder {
                    query: own,
                    inherits: true,
                    detached: false,
                };
                continue;
            }
            merged = merge(merged, filter);
            let whole = convert_filter(&merged);
            let stepwise = effective.and(own.condition.clone());
            let same = conjuncts(&stepwise) == conjuncts(&whole.condition);
            effective = if same {
                stepwise
            } else {
                whole.condition.clone()
            };
            result = ConvertedFolder {
                query: if same { own } else { whole },
                inherits: same,
                detached: !same && depth > 0,
            };
        }
        converted.push(result);
    }
    converted
}

/// 旧规则怎么把父子两层合成一份。
fn merge(parent: LegacyFilter, child: &LegacyFilter) -> LegacyFilter {
    fn joined<T: Clone>(parent: Option<Vec<T>>, child: &Option<Vec<T>>) -> Option<Vec<T>> {
        let mut items = parent.unwrap_or_default();
        items.extend(child.iter().flatten().cloned());
        (!items.is_empty()).then_some(items)
    }
    let lines = |parent: Option<String>, child: &Option<String>| {
        let lines = parent.iter().chain(child).cloned().collect::<Vec<_>>();
        (!lines.is_empty()).then(|| lines.join("\n"))
    };
    let kinds = match (&parent.asset_kinds, &child.asset_kinds) {
        (Some(parent), Some(child)) => Some(intersect(parent, child)),
        (parent, child) => child.clone().or_else(|| parent.clone()),
    };
    let known_mode = |mode: &Option<String>| {
        mode.clone().filter(|mode| {
            let mode = mode.trim().to_lowercase();
            ["or", "any", "some", "and", "all"].contains(&mode.as_str())
        })
    };
    LegacyFilter {
        query: lines(parent.query, &child.query),
        path_prefix: lines(parent.path_prefix, &child.path_prefix),
        exclude_query: lines(parent.exclude_query, &child.exclude_query),
        exclude_path_prefixes: joined(parent.exclude_path_prefixes, &child.exclude_path_prefixes),
        tags: joined(parent.tags, &child.tags),
        formats: joined(parent.formats, &child.formats),
        asset_kinds: kinds,
        colors: joined(parent.colors, &child.colors),
        shapes: joined(parent.shapes, &child.shapes),
        metadata_filters: joined(parent.metadata_filters, &child.metadata_filters),
        exclude_tags: joined(parent.exclude_tags, &child.exclude_tags),
        exclude_formats: joined(parent.exclude_formats, &child.exclude_formats),
        exclude_asset_kinds: joined(parent.exclude_asset_kinds, &child.exclude_asset_kinds),
        exclude_metadata_filters: joined(
            parent.exclude_metadata_filters,
            &child.exclude_metadata_filters,
        ),
        exclude_number_filters: joined(
            parent.exclude_number_filters,
            &child.exclude_number_filters,
        ),
        exclude_date_filters: joined(parent.exclude_date_filters, &child.exclude_date_filters),
        number_filters: joined(parent.number_filters, &child.number_filters),
        date_filters: joined(parent.date_filters, &child.date_filters),
        min_rating: match (parent.min_rating, child.min_rating) {
            (Some(parent), Some(child)) => Some(parent.max(child)),
            (parent, child) => parent.or(child),
        },
        match_mode: known_mode(&child.match_mode).or(parent.match_mode),
        sort: child.sort.clone().or(parent.sort),
        limit: child.limit.or(parent.limit),
        facet_filters: joined(parent.facet_filters, &child.facet_filters),
    }
}

/// 类型取交集；没有交集时留一个不存在的类型，表示什么也不列。
fn intersect(parent: &[String], child: &[String]) -> Vec<String> {
    let (parent, child) = (filled(parent), filled(child));
    if parent.is_empty() || child.is_empty() {
        return if child.is_empty() { parent } else { child };
    }
    let shared = child
        .into_iter()
        .filter(|kind| parent.iter().any(|item| item.eq_ignore_ascii_case(kind)))
        .collect::<Vec<_>>();
    if shared.is_empty() {
        vec!["-".to_string()]
    } else {
        shared
    }
}

/// 要同时满足的各项，用来比较两棵树是不是一回事：去重，被别的项包住的宽条件去掉。
fn conjuncts(condition: &Condition) -> BTreeMap<String, Condition> {
    fn collect(condition: &Condition, parts: &mut BTreeMap<String, Condition>) {
        match condition {
            Condition::All(items) => items.all.iter().for_each(|item| collect(item, parts)),
            Condition::None(items) if items.none.len() > 1 => items
                .none
                .iter()
                .for_each(|item| collect(&Condition::none([item.clone()]), parts)),
            part => {
                parts.insert(
                    serde_json::to_string(part).unwrap_or_default(),
                    part.clone(),
                );
            }
        }
    }
    let mut parts = BTreeMap::new();
    collect(condition, &mut parts);
    let all = parts.values().cloned().collect::<Vec<_>>();
    parts.retain(|_, part| !all.iter().any(|other| other != part && covers(part, other)));
    parts
}

/// `narrow` 满足时 `wide` 一定满足。只认转换里会出现的几种，认不出时当作不是。
fn covers(wide: &Condition, narrow: &Condition) -> bool {
    let (Condition::Field(wide), Condition::Field(narrow)) = (wide, narrow) else {
        return false;
    };
    if wide.field != narrow.field || wide.op != narrow.op {
        return false;
    }
    match wide.op.as_str() {
        "within" => narrow
            .value
            .as_str()
            .zip(wide.value.as_str())
            .is_some_and(|(inner, outer)| {
                inner
                    .strip_prefix(outer)
                    .is_some_and(|rest| rest.starts_with('/'))
            }),
        "gte" => narrow.value.as_f64() > wide.value.as_f64(),
        "is" => {
            let lowered = |leaf: &FieldCondition| {
                serde_json::from_value::<Vec<String>>(leaf.value.clone())
                    .unwrap_or_default()
                    .iter()
                    .map(|item| item.to_lowercase())
                    .collect::<HashSet<_>>()
            };
            // 列表字段可以同时有几个值，窄的那个满足时宽的照样满足。
            lowered(narrow).is_subset(&lowered(wide))
        }
        _ => false,
    }
}

fn filled<T: AsRef<str>>(values: impl IntoIterator<Item = T>) -> Vec<String> {
    let mut kept = Vec::new();
    for value in values {
        let value = value.as_ref().trim();
        if !value.is_empty() && !kept.iter().any(|item| item == value) {
            kept.push(value.to_string());
        }
    }
    kept
}

/// 旧排序字段换成现在的名字；不认识的以前等于按路径，不写就是。
fn convert_sort(sort: &SearchSort) -> Option<SearchSort> {
    let field = sort.field.trim();
    let field = match field.to_lowercase().as_str() {
        "filename" | "name" => "name",
        "path" => "path",
        "size" | "sizebytes" => "sizeBytes",
        "modified" | "modifiedat" => "modifiedAt",
        "rating" => "rating",
        "random" => "random",
        lower if lower.starts_with("metadata.") => field,
        _ => return None,
    };
    let descending = sort.direction.trim().eq_ignore_ascii_case("desc");
    Some(SearchSort {
        field: field.to_string(),
        direction: if descending { "desc" } else { "asc" }.to_string(),
    })
}

/// 读来源里存的智能文件夹，旧写法一起转换。
pub(in super::super) fn read_smart_folders<'de, D: serde::Deserializer<'de>>(
    source: D,
) -> Result<Vec<SmartFolder>, D::Error> {
    use serde::de::Error;
    let mut items = Vec::<serde_json::Value>::deserialize(source)?;
    let legacy = items
        .iter()
        .enumerate()
        .filter(|(_, item)| item.get("query").is_none())
        .filter_map(|(index, item)| {
            let id = item.get("smartFolderId")?.as_str()?.to_string();
            let parent_id = item.get("parentId").and_then(serde_json::Value::as_str);
            let filter = item
                .get("filter")
                .cloned()
                .unwrap_or_else(|| serde_json::json!({}));
            Some((
                index,
                LegacyFolder {
                    id,
                    parent_id: parent_id.map(str::to_string),
                    filter: LegacyFilter::read(&filter.to_string()),
                },
            ))
        })
        .collect::<Vec<_>>();
    let (indexes, folders): (Vec<_>, Vec<_>) = legacy.into_iter().unzip();
    for (index, converted) in indexes.into_iter().zip(convert_folders(&folders)) {
        items[index]["query"] = serde_json::to_value(&converted.query).map_err(D::Error::custom)?;
        items[index]["inherits"] = converted.inherits.into();
        items[index]["detachedByUpgrade"] = converted.detached.into();
    }
    items
        .into_iter()
        .map(|item| serde_json::from_value(item).map_err(D::Error::custom))
        .collect()
}

/// 只有一项时不多包一层。
fn together(items: impl IntoIterator<Item = Condition>) -> Condition {
    let mut items = items.into_iter().collect::<Vec<_>>();
    if items.len() == 1 {
        items.remove(0)
    } else {
        Condition::all(items)
    }
}

fn within(folder: String) -> Condition {
    let folder = normalize_directory_path(&folder).unwrap_or(folder);
    Condition::field("asset.folder", "within", folder)
}

fn one_of(field: &str, values: Vec<String>) -> Option<Condition> {
    (!values.is_empty()).then(|| Condition::field(field, "is", values))
}

/// 元数据文字条件：同一个键的几个值是「或」。颜色和形状从元数据条件里分出来，成为自己的字段。
fn convert_texts(filters: &[LegacyText]) -> Vec<Condition> {
    let mut grouped = BTreeMap::<&str, Vec<String>>::new();
    for filter in filters {
        let (key, value) = (filter.key.trim(), filter.value.trim());
        if !key.is_empty() && !value.is_empty() {
            grouped.entry(key).or_default().push(value.to_string());
        }
    }
    grouped
        .into_iter()
        .map(|(key, values)| {
            let values = filled(values);
            match key {
                "color" => {
                    let hex = |value: &String| hex_rgb(value).is_some();
                    let near = values
                        .iter()
                        .filter(|value| {
                            hex(value) || color_family::named(&value.to_lowercase()).is_some()
                        })
                        .cloned()
                        .collect::<Vec<_>>();
                    let texts = values
                        .into_iter()
                        .filter(|value| !hex(value))
                        .collect::<Vec<_>>();
                    any_of([("media.color", "near", near), (key, "contains", texts)])
                }
                "shape" => {
                    let known = values.iter().filter_map(|value| shape(value)).collect();
                    any_of([("media.shape", "is", known), (key, "contains", values)])
                }
                key => Condition::field(key, "contains", values),
            }
        })
        .collect()
}

fn any_of<const N: usize>(parts: [(&str, &str, Vec<String>); N]) -> Condition {
    let mut parts = parts
        .into_iter()
        .filter(|(_, _, values)| !values.is_empty())
        .map(|(field, op, values)| Condition::field(field, op, values))
        .collect::<Vec<_>>();
    if parts.len() == 1 {
        parts.remove(0)
    } else {
        Condition::any(parts)
    }
}

/// 旧形状条件里写的名字。
fn shape(name: &str) -> Option<String> {
    Some(
        match name.trim().to_lowercase().as_str() {
            "landscape" | "horizontal" | "横图" | "横向" | "横版" => "landscape",
            "portrait" | "vertical" | "竖图" | "竖向" | "竖版" => "portrait",
            "square" | "方图" | "方形" | "正方形" => "square",
            "panorama" | "panoramic" | "全景" | "长图" => "panorama",
            _ => return None,
        }
        .to_string(),
    )
}

fn convert_numbers(filters: &Option<Vec<LegacyNumber>>) -> Vec<Condition> {
    filters
        .iter()
        .flatten()
        .filter(|filter| !filter.key.trim().is_empty())
        .filter(|filter| filter.min.is_some() || filter.max.is_some())
        .map(|filter| {
            range(
                &filter.key,
                serde_json::json!(filter.min),
                serde_json::json!(filter.max),
            )
        })
        .collect()
}

fn bound(text: &Option<String>) -> Option<&str> {
    text.as_deref()
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

fn convert_dates(filters: &Option<Vec<LegacyDate>>) -> Vec<Condition> {
    filters
        .iter()
        .flatten()
        .filter(|filter| !filter.key.trim().is_empty())
        .map(|filter| (&filter.key, bound(&filter.from), bound(&filter.to)))
        .filter(|(_, from, to)| from.is_some() || to.is_some())
        .map(|(key, from, to)| range(key, serde_json::json!(from), serde_json::json!(to)))
        .collect()
}

fn range(key: &str, min: serde_json::Value, max: serde_json::Value) -> Condition {
    let key = key.trim();
    if max.is_null() {
        Condition::field(key, "gte", min)
    } else if min.is_null() {
        Condition::field(key, "lte", max)
    } else {
        Condition::field(key, "between", vec![min, max])
    }
}
