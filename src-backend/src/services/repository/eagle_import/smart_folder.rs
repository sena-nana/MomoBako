//! Eagle 智能文件夹转成条件树。
//!
//! Eagle 的条件分几组，组内的规则按 `match` 取「且」或「或」，`boolean` 为假时整组反过来。
//! 有一条规则认不出来就整个跳过并写进导入报告，不悄悄少一个条件：那样会列出不该列的东西。

use super::super::*;
use super::fields::{normalize_non_empty_string, normalize_text_values};
use super::plan::{warning, SmartFolderPlan};
use super::planner::prefix_relative_path;
use serde_json::{json, Map, Value};
use std::collections::BTreeSet;

/// 写在智能文件夹自己身上、不是条件的键。
const OWN_KEYS: &[&str] = &[
    "id",
    "uuid",
    "smartFolderId",
    "name",
    "title",
    "label",
    "icon",
    "iconColor",
    "description",
    "sortOrder",
    "order",
    "sort",
    "sortBy",
    "orderBy",
    "sortDirection",
    "orderDirection",
    "direction",
    "limit",
    "maxResults",
    "maxCount",
    "match",
    "matchMode",
    "logic",
    "join",
    "combinator",
    "boolean",
    "conditions",
    "rules",
    "filters",
    "filter",
    "children",
    "parent",
    "parentId",
    "modificationTime",
    "imagesMappings",
    "isExpand",
    "orderByFolder",
];

impl SmartFolderPlan {
    /// 存进资源库的样子。
    pub(super) fn record(&self, repo_id: &str, now: &str) -> SmartFolder {
        SmartFolder {
            smart_folder_id: self.smart_folder_id.clone(),
            repo_id: repo_id.to_string(),
            parent_id: self.parent_id.clone(),
            name: self.name.clone(),
            query: self.query.clone(),
            inherits: self.inherits,
            detached_by_upgrade: self.detached_by_upgrade,
            sort_order: self.sort_order,
            created_at: now.to_string(),
            updated_at: now.to_string(),
        }
    }
}

/// 转换规则要用的位置信息。
struct Places<'a> {
    /// Eagle 文件夹编号对应的路径。
    folders: &'a BTreeMap<String, String>,
    /// 导入到资源库的哪个文件夹下面。
    parent: &'a str,
}

/// 读出来的智能文件夹，和没读进来的原文。
#[derive(Default)]
pub(super) struct SmartFolderPlans {
    pub(super) plans: Vec<SmartFolderPlan>,
    /// `metadata.json` 的 `smartFolders` 和 `saved-filters.json` 里各有哪些没读进来，写回时要留着。
    pub(super) unread: [Vec<Value>; 2],
}

pub(super) fn build_smart_folder_plans(
    repo_id: &str,
    library_smart_folders: Option<&Value>,
    saved_filters: Option<&Value>,
    folder_index: &BTreeMap<String, String>,
    parent_path: &str,
    warnings: &mut Vec<EagleLibraryImportWarning>,
) -> SmartFolderPlans {
    let places = Places {
        folders: folder_index,
        parent: parent_path,
    };
    let mut found = SmartFolderPlans::default();
    let SmartFolderPlans { plans, unread } = &mut found;
    let mut used_ids = BTreeSet::new();
    for ((source, entries), unread) in [
        ("smartFolders", library_smart_folders),
        ("saved-filters", saved_filters),
    ]
    .into_iter()
    .zip(unread)
    {
        let mut skip = |reason: &str, details: Value| {
            warnings.push(
                warning("skippedSmartFolder")
                    .with_reason(reason)
                    .with_details(details)
                    .into(),
            );
        };
        let Some(entries) = entries else {
            continue;
        };
        let Some(entries) = entries.as_array() else {
            skip("source is not a list", json!({ "source": source }));
            continue;
        };
        for original in entries {
            let Some(entry) = original.as_object() else {
                unread.push(original.clone());
                skip("entry is not an object", json!({ "source": source }));
                continue;
            };
            let named = |keys: &[&str]| {
                keys.iter()
                    .find_map(|key| normalize_non_empty_string(entry.get(*key)?))
            };
            if let Some(written) = entry.get("query").filter(|query| query.is_object()) {
                match written_back(entry, written, &places, plans.len() as i64) {
                    // 写回时两个文件里各有一份。
                    Ok(plan) if used_ids.insert(plan.smart_folder_id.clone()) => plans.push(plan),
                    Ok(_) => {}
                    Err(reason) => {
                        unread.push(original.clone());
                        skip(&reason, json!({ "source": source, "conditions": entry }));
                    }
                }
                continue;
            }
            let source_id = named(&["id", "uuid", "smartFolderId"])
                .unwrap_or_else(|| format!("{source}-{}", plans.len()));
            let name = named(&["name", "title", "label"]).unwrap_or_else(|| {
                let short = source_id.chars().take(8).collect::<String>();
                format!("Smart Folder {short}")
            });
            let details = json!({
                "source": source, "sourceId": source_id, "name": name, "conditions": entry,
            });
            let children = entry
                .get("children")
                .filter(|children| children.as_array().is_some_and(|items| !items.is_empty()));
            if children.is_some() {
                skip("nested smart folders are not imported", details.clone());
            }
            match convert(entry, &places) {
                Ok(query) if query.condition.is_empty() => {
                    unread.push(original.clone());
                    skip("smart folder has no conditions", details);
                }
                Ok(query) => {
                    if let Some(children) = children {
                        // 这一个自己读进来了，里面的没有：留一个没有条件的壳装着它们。
                        unread.push(json!({ "id": source_id, "name": name, "children": children }));
                    }
                    plans.push(SmartFolderPlan {
                        smart_folder_id: unique_smart_folder_id(
                            repo_id,
                            source,
                            &source_id,
                            &name,
                            &mut used_ids,
                        ),
                        source_id,
                        name,
                        query,
                        parent_id: None,
                        inherits: true,
                        detached_by_upgrade: false,
                        sort_order: plans.len() as i64,
                    });
                }
                Err(reason) => {
                    unread.push(original.clone());
                    skip(&reason, details);
                }
            }
        }
    }
    found
}

/// 条件里写的位置挪到导入的那个文件夹下面。
fn relocated(condition: Condition, parent: &str) -> Condition {
    let every = |items: Vec<Condition>| {
        let items = items.into_iter();
        items.map(|item| relocated(item, parent)).collect()
    };
    match condition {
        Condition::All(AllOf { all }) => Condition::All(AllOf { all: every(all) }),
        Condition::Any(AnyOf { any }) => Condition::Any(AnyOf { any: every(any) }),
        Condition::None(NoneOf { none }) => Condition::None(NoneOf { none: every(none) }),
        Condition::Field(mut leaf)
            if leaf.field == "asset.folder" || (leaf.field == "asset.path" && leaf.op == "is") =>
        {
            let moved = |value: &mut Value| {
                if let Value::String(path) = value {
                    *path = prefix_relative_path(parent, path);
                }
            };
            match &mut leaf.value {
                Value::Array(values) => values.iter_mut().for_each(moved),
                value => moved(value),
            }
            Condition::Field(leaf)
        }
        other => other,
    }
}

/// 本程序写回 Eagle 库里的智能文件夹：编号、上一级和条件树原样读回。
fn written_back(
    entry: &Map<String, Value>,
    query: &Value,
    places: &Places<'_>,
    order: i64,
) -> Result<SmartFolderPlan, String> {
    let text = |key: &str| normalize_non_empty_string(entry.get(key)?);
    let flag = |key: &str, default| entry.get(key).and_then(Value::as_bool).unwrap_or(default);
    let id = text("id").ok_or("smart folder has no id")?;
    let mut query =
        EntryQuery::deserialize(query).map_err(|error| format!("unreadable query: {error}"))?;
    if !places.parent.is_empty() {
        query.condition = relocated(query.condition, places.parent);
    }
    Ok(SmartFolderPlan {
        name: text("name").unwrap_or_else(|| id.clone()),
        smart_folder_id: id.clone(),
        source_id: id,
        query,
        parent_id: text("parentId"),
        inherits: flag("inherits", true),
        detached_by_upgrade: flag("detachedByUpgrade", false),
        sort_order: entry
            .get("sortOrder")
            .and_then(Value::as_i64)
            .unwrap_or(order),
    })
}

fn convert(entry: &Map<String, Value>, places: &Places<'_>) -> Result<EntryQuery, String> {
    let root = entry
        .get("filter")
        .and_then(Value::as_object)
        .unwrap_or(entry);
    // 本程序以前写进 Eagle 库里的平铺筛选。
    if root.contains_key("matchMode") {
        let filter = serde_json::from_value(Value::Object(root.clone()))
            .map_err(|error| format!("unreadable filter: {error}"))?;
        return Ok(convert_filter(&filter));
    }
    let mut items = Vec::new();
    for (key, value) in root {
        if !OWN_KEYS.contains(&key.as_str()) {
            items.extend(direct(key, value, places)?);
        }
    }
    items.extend(rules_of(root, places)?);
    let mut query = EntryQuery::of(joined(root, items)?);
    query.sort = sort_of(root).into_iter().collect();
    query.limit = ["limit", "maxResults", "maxCount"]
        .iter()
        .find_map(|key| json_value_to_f64(root.get(*key)?))
        .filter(|limit| *limit >= 1.0)
        .map(|limit| limit as usize);
    Ok(query)
}

/// 一组规则按 `match` 合起来，`boolean` 为假时反过来。
fn joined(group: &Map<String, Value>, items: Vec<Condition>) -> Result<Condition, String> {
    let any = ["match", "logic", "join", "combinator"]
        .iter()
        .find_map(|key| normalize_non_empty_string(group.get(*key)?))
        .is_some_and(|mode| matches!(mode.to_lowercase().as_str(), "or" | "any" | "some"));
    let negated = match group.get("boolean") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(positive)) => !positive,
        Some(Value::String(text)) if text.eq_ignore_ascii_case("true") => false,
        Some(Value::String(text)) if text.eq_ignore_ascii_case("false") => true,
        Some(other) => return Err(format!("unsupported boolean: {other}")),
    };
    let items = items
        .into_iter()
        .filter(|item| !item.is_empty())
        .collect::<Vec<_>>();
    let condition = if any && items.len() > 1 {
        Condition::all([Condition::any(items)])
    } else {
        items.into_iter().fold(Condition::default(), Condition::and)
    };
    Ok(if negated && !condition.is_empty() {
        Condition::all([Condition::none([condition])])
    } else {
        condition
    })
}

/// 一层里的规则，里面可以再分组。
fn rules_of(root: &Map<String, Value>, places: &Places<'_>) -> Result<Vec<Condition>, String> {
    let Some(rules) = ["conditions", "rules", "filters"]
        .iter()
        .find_map(|key| root.get(*key))
    else {
        return Ok(Vec::new());
    };
    let rules = rules
        .as_array()
        .ok_or("filter conditions are not a supported shape")?;
    let mut items = Vec::new();
    for item in rules {
        let item = item
            .as_object()
            .ok_or("filter condition is not an object")?;
        if ["conditions", "rules", "filters"]
            .iter()
            .any(|key| item.contains_key(*key))
        {
            let inner = rules_of(item, places)?;
            items.push(joined(item, inner)?);
            continue;
        }
        let text = |keys: &[&str]| {
            keys.iter()
                .find_map(|key| normalize_non_empty_string(item.get(*key)?))
                .unwrap_or_default()
        };
        let value = [
            "value",
            "values",
            "keyword",
            "keywords",
            "text",
            "folderId",
            "folderIds",
        ]
        .iter()
        .find_map(|key| item.get(*key))
        .cloned()
        .unwrap_or_default();
        items.push(rule(
            &simplified(&text(&["property", "field", "key", "type", "name"])),
            &simplified(&text(&["method", "operator", "op", "matcher"])),
            &value,
            item.get("unit"),
            places,
        )?);
    }
    Ok(items)
}

/// 直接写在智能文件夹上的条件，例如 `tags: [...]`、`minWidth: 100`、`excludeTags: [...]`。
fn direct(key: &str, value: &Value, places: &Places<'_>) -> Result<Option<Condition>, String> {
    if value.is_null() {
        return Ok(None);
    }
    let key = simplified(key);
    let (key, negated) = match key
        .strip_prefix("excluded")
        .or_else(|| key.strip_prefix("exclude"))
    {
        Some(rest) => (rest, true),
        None => (key.as_str(), false),
    };
    let (key, method) = match (key.strip_prefix("min"), key.strip_prefix("max")) {
        (Some(rest), _) => (rest, "gte"),
        (_, Some(rest)) => (rest, "lte"),
        _ => (key, ""),
    };
    let condition = rule(key, method, value, None, places)?;
    Ok(Some(if negated {
        Condition::none([condition])
    } else {
        condition
    }))
}

/// 规则管的是哪个字段。
enum Target {
    Text(&'static str),
    Everything,
    Folder,
    Path,
    Color,
    Shape,
    Number(&'static str),
    Time(&'static str),
}

fn target(property: &str) -> Option<Target> {
    Some(match property {
        "keyword" | "keywords" | "query" | "text" | "all" => Target::Everything,
        "name" | "filename" => Target::Text("asset.name"),
        "tag" | "tags" => Target::Text("tags"),
        "format" | "formats" | "ext" | "extension" | "extensions" | "type" | "filetype"
        | "filetypes" => Target::Text("asset.extension"),
        "annotation" | "note" | "notes" | "comment" | "comments" => Target::Text("comment"),
        "url" | "link" | "website" => Target::Text("link"),
        "folder" | "folders" | "folderid" | "folderids" => Target::Folder,
        "path" | "paths" | "pathprefix" | "pathprefixes" | "folderpath" => Target::Path,
        "color" | "colors" => Target::Color,
        "shape" | "shapes" => Target::Shape,
        "rating" | "score" | "star" => Target::Number("rating"),
        "width" => Target::Number("width"),
        "height" => Target::Number("height"),
        "size" | "filesize" | "originalsizebytes" => Target::Number("asset.sizeBytes"),
        "createdat" | "created" | "btime" => Target::Time("fileCreatedAt"),
        "modifiedat" | "mtime" | "updatedat" => Target::Time("fileModifiedAt"),
        "importedat" | "addedat" | "createtime" | "modificationtime" => {
            Target::Time("asset.addedAt")
        }
        _ => return None,
    })
}

/// 一条规则。`method` 已经去掉符号、转成小写。
fn rule(
    property: &str,
    method: &str,
    value: &Value,
    unit: Option<&Value>,
    places: &Places<'_>,
) -> Result<Condition, String> {
    let target = target(property).ok_or_else(|| format!("unsupported field: {property}"))?;
    let unsupported = || format!("unsupported operator: {property} {method}");
    // 反过来的写法先还原成正的，最后包一层 `none`。
    let (method, negated) = match method {
        "not" | "ne" | "neq" | "notequals" | "unequal" | "exclude" => ("", true),
        "notcontains" | "doesnotcontain" | "uncontain" => ("contain", true),
        "notempty" => ("empty", true),
        method => (method, false),
    };
    let texts = normalize_text_values(Some(value));
    let condition = match (target, method) {
        (Target::Text(field), "empty") => Condition::field(field, "empty", Value::Null),
        (Target::Folder, "empty") => Condition::field("asset.folder", "empty", Value::Null),
        (_, _) if texts.is_empty() => {
            return Err(format!("condition has no value: {property}"));
        }
        // 标签写了几个时默认要全有，`union` 是有一个就行。
        (Target::Text("tags"), "intersection" | "") => all_of(
            "tags",
            if method.is_empty() { "contains" } else { "is" },
            texts,
        ),
        (Target::Text("tags"), "union" | "contain" | "contains") => {
            Condition::field("tags", "is", texts)
        }
        (Target::Text("asset.extension"), "" | "equal" | "equals" | "is" | "eq" | "in") => {
            let formats = texts
                .iter()
                .map(|format| format.trim_start_matches('.').to_lowercase())
                .collect::<Vec<_>>();
            Condition::field("asset.extension", "is", formats)
        }
        (Target::Text(field), "equal" | "equals" | "is" | "eq") => {
            Condition::field(field, "is", texts)
        }
        (Target::Text(field), "" | "contain" | "contains") => {
            Condition::field(field, "contains", texts)
        }
        (Target::Everything, "" | "contain" | "contains") => {
            all_of("asset.text", "contains", texts)
        }
        (Target::Folder, "" | "union" | "intersection" | "equal" | "is" | "in" | "contain") => {
            let folders = texts
                .iter()
                .map(|id| {
                    places
                        .folders
                        .get(id)
                        .cloned()
                        .ok_or_else(|| format!("unknown folder id: {id}"))
                })
                .collect::<Result<Vec<_>, _>>()?;
            if method == "intersection" {
                all_of("asset.folder", "within", folders)
            } else {
                Condition::field("asset.folder", "within", folders)
            }
        }
        (Target::Path, "" | "is" | "contain" | "contains" | "equal") => {
            let folders = texts
                .iter()
                .map(|path| {
                    prefix_relative_path(places.parent, path.replace('\\', "/").trim_matches('/'))
                })
                .collect::<Vec<_>>();
            Condition::field("asset.folder", "within", folders)
        }
        (Target::Color, "" | "similar" | "accuracy" | "is" | "equal" | "contain") => {
            if texts.iter().any(|color| hex_rgb(color).is_none()) {
                Condition::field("color", "contains", texts)
            } else {
                Condition::field("media.color", "near", texts)
            }
        }
        (Target::Shape, "" | "is" | "equal" | "contain" | "union") => {
            let shapes = texts
                .iter()
                .map(|shape| match simplified(shape).as_str() {
                    shape @ ("landscape" | "portrait" | "square") => Ok(shape.to_string()),
                    shape if shape.starts_with("panorami") || shape == "panorama" => {
                        Ok("panorama".to_string())
                    }
                    _ => Err(format!("unsupported shape: {shape}")),
                })
                .collect::<Result<Vec<_>, _>>()?;
            Condition::field("media.shape", "is", shapes)
        }
        (Target::Number(field), method) => {
            let factor = match unit.and_then(normalize_non_empty_string) {
                Some(unit) if field == "asset.sizeBytes" => match unit.to_lowercase().as_str() {
                    "b" => 1.0,
                    "kb" => 1024.0,
                    "mb" => 1024.0 * 1024.0,
                    "gb" => 1024.0 * 1024.0 * 1024.0,
                    _ => return Err(format!("unsupported unit: {unit}")),
                },
                _ => 1.0,
            };
            let bounds = texts
                .iter()
                .map(|text| text.parse::<f64>().map(|number| json!(number * factor)))
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| format!("value is not numeric: {property}"))?;
            // 评分只写一个数时是「至少几星」，其余字段是正好。
            let method = match (field, method) {
                ("rating", "") => "gte",
                (_, method) => method,
            };
            range(field, method, bounds).ok_or_else(unsupported)?
        }
        (Target::Time(field), "within") => {
            let days = texts[0]
                .parse::<f64>()
                .map_err(|_| format!("value is not numeric: {property}"))?;
            Condition::field(field, "withinDays", days)
        }
        (Target::Time(field), method) => {
            let bounds = texts
                .iter()
                .map(|text| time(text).map(Value::String))
                .collect::<Option<Vec<_>>>()
                .ok_or_else(|| format!("value is not a date: {property}"))?;
            range(field, method, bounds).ok_or_else(unsupported)?
        }
        _ => return Err(unsupported()),
    };
    Ok(if negated {
        Condition::none([condition])
    } else {
        condition
    })
}

/// 每个值都要满足。
fn all_of(field: &str, op: &str, values: Vec<String>) -> Condition {
    Condition::all(
        values
            .into_iter()
            .map(|value| Condition::field(field, op, value)),
    )
}

/// 数和时间的比较。
fn range(field: &str, method: &str, mut bounds: Vec<Value>) -> Option<Condition> {
    let op = match method {
        "gte" | "min" | "atleast" | ">=" => "gte",
        "lte" | "max" | "atmost" | "<=" => "lte",
        "gt" | "greaterthan" | "after" | ">" => "gt",
        "lt" | "lessthan" | "before" | "<" => "lt",
        "between" | "range" if bounds.len() == 2 => "between",
        "" | "is" | "eq" | "equal" | "equals" | "on" | "=" => {
            if bounds.len() == 1 {
                bounds.push(bounds[0].clone());
            }
            "between"
        }
        _ => return None,
    };
    Some(if op == "between" {
        Condition::field(field, op, bounds)
    } else {
        Condition::field(field, op, bounds.swap_remove(0))
    })
}

/// 日期、完整时间，或 Eagle 存的毫秒、秒时间戳。
fn time(text: &str) -> Option<String> {
    if let Ok(number) = text.parse::<f64>() {
        let seconds = if number > 10_000_000_000.0 {
            number / 1000.0
        } else {
            number
        };
        return (seconds > 0.0)
            .then(|| OffsetDateTime::from_unix_timestamp(seconds as i64).ok())??
            .format(&Rfc3339)
            .ok();
    }
    let day = text.get(..10)?.replace('/', "-");
    parse_rfc3339_timestamp(&format!("{day}T00:00:00Z"))?;
    Some(if parse_rfc3339_timestamp(text).is_some() {
        text.to_string()
    } else {
        day
    })
}

fn sort_of(root: &Map<String, Value>) -> Option<SearchSort> {
    let sort = ["sort", "sortBy", "orderBy", "order"]
        .iter()
        .find_map(|key| root.get(*key))?;
    let inner = sort.as_object();
    let field = match inner {
        Some(sort) => normalize_non_empty_string(sort.get("field").or_else(|| sort.get("key"))?)?,
        None => normalize_non_empty_string(sort)?,
    };
    let field = match simplified(&field).as_str() {
        "name" | "filename" => "name",
        "path" | "folderpath" => "path",
        "rating" => "rating",
        "size" | "filesize" | "originalsizebytes" => "sizeBytes",
        "modifiedat" | "updatedat" | "mtime" => "modifiedAt",
        "width" => "metadata.width",
        "height" => "metadata.height",
        "createdat" | "filecreatedat" | "btime" => "metadata.fileCreatedAt",
        "importedat" | "addedtolibraryat" => "asset.addedAt",
        "random" => "random",
        _ => return None,
    };
    let direction = ["sortDirection", "direction", "orderDirection"]
        .iter()
        .find_map(|key| root.get(*key))
        .or_else(|| inner?.get("direction"))
        .and_then(normalize_non_empty_string);
    let descending = direction.is_some_and(|direction| direction.eq_ignore_ascii_case("desc"));
    Some(SearchSort {
        field: field.to_string(),
        direction: if descending { "desc" } else { "asc" }.to_string(),
    })
}

/// 去掉大小写和分隔符的差别；只有符号的比较（`>=`）原样留着。
fn simplified(text: &str) -> String {
    if !text.chars().any(|ch| ch.is_ascii_alphanumeric()) {
        return text.trim().to_string();
    }
    text.chars()
        .filter(char::is_ascii_alphanumeric)
        .flat_map(char::to_lowercase)
        .collect()
}

fn unique_smart_folder_id(
    repo_id: &str,
    source: &str,
    source_id: &str,
    name: &str,
    used_ids: &mut BTreeSet<String>,
) -> String {
    let base = slugify_ascii_component(&format!("smart-{repo_id}-{source}-{source_id}-{name}"));
    let mut candidate = base.clone();
    let mut index = 2;
    while !used_ids.insert(candidate.clone()) {
        candidate = format!("{base}-{index}");
        index += 1;
    }
    candidate
}

#[cfg(test)]
mod tests {
    use super::*;

    fn converted(entry: Value) -> Result<Value, String> {
        let folders = BTreeMap::from([("F1".to_string(), "导入/海报".to_string())]);
        let places = Places {
            folders: &folders,
            parent: "导入",
        };
        let entry = entry.as_object().unwrap();
        convert(entry, &places).map(|query| serde_json::to_value(query).unwrap())
    }

    /// 没读进来的留着原文；本程序写回的条件导入到别处时，位置跟着挪。
    #[test]
    fn unread_entries_are_kept_and_places_move_along() {
        let strange = json!({ "id": "odd", "name": "怪", "conditions": [{ "rules": [
            { "property": "以后才有", "method": "is", "value": 1 },
        ] }] });
        let inner = json!([{ "id": "in", "tags": ["甲"] }]);
        let outer = json!({ "id": "out", "name": "外", "tags": ["乙"], "children": inner });
        let ours = json!({ "id": "smart-1", "name": "我们的", "query": { "version": 1, "where": {
            "none": [{ "field": "asset.folder", "op": "within", "value": "角色" },
                     { "field": "asset.path", "op": "is", "value": ["a.png"] }]
        } } });
        let entries = json!([strange, outer, ours]);
        let found = build_smart_folder_plans(
            "repo",
            Some(&entries),
            None,
            &BTreeMap::new(),
            "导入",
            &mut Vec::new(),
        );
        assert_eq!(
            found.unread[0],
            [
                strange,
                json!({ "id": "out", "name": "外", "children": inner })
            ]
        );
        assert_eq!(found.plans.len(), 2);
        assert_eq!(
            found.plans[1].query.condition,
            Condition::none([
                Condition::field("asset.folder", "within", "导入/角色"),
                Condition::field("asset.path", "is", vec!["导入/a.png"]),
            ])
        );
        // 留下来的再读一遍还是读不进来，不会越留越多。
        let kept = Value::Array(found.unread[0].clone());
        let again = build_smart_folder_plans(
            "repo",
            Some(&kept),
            None,
            &BTreeMap::new(),
            "",
            &mut Vec::new(),
        );
        assert!(again.plans.is_empty());
        assert_eq!(again.unread[0], found.unread[0]);
    }

    fn leaf(field: &str, op: &str, value: Value) -> Value {
        json!({ "field": field, "op": op, "value": value })
    }

    /// 几组规则、组内取或、整组反过来，都照原样变成一棵树。
    #[test]
    fn grouped_rules_become_a_tree() {
        let query = converted(json!({
            "id": "S1", "name": "大图", "conditions": [
                { "match": "OR", "boolean": "TRUE", "rules": [
                    { "property": "tags", "method": "union", "value": ["海报", "封面"] },
                    { "property": "folders", "method": "union", "value": ["F1"] }
                ] },
                { "match": "AND", "boolean": "FALSE", "rules": [
                    { "property": "name", "method": "contain", "value": "草稿" }
                ] },
                { "rules": [
                    { "property": "fileSize", "method": ">=", "value": [5], "unit": "MB" },
                    { "property": "btime", "method": "within", "value": "7" }
                ] }
            ],
            "sort": { "field": "importedAt", "direction": "desc" }, "limit": 20
        }))
        .unwrap();
        assert_eq!(
            query["where"],
            json!({ "all": [
                { "any": [
                    leaf("tags", "is", json!(["海报", "封面"])),
                    leaf("asset.folder", "within", json!(["导入/海报"])),
                ] },
                { "none": [{ "all": [leaf("asset.name", "contains", json!(["草稿"]))] }] },
                leaf("asset.sizeBytes", "gte", json!(5242880.0)),
                leaf("fileCreatedAt", "withinDays", json!(7.0)),
            ] })
        );
        assert_eq!(
            query["sort"],
            json!([{ "field": "asset.addedAt", "direction": "desc" }])
        );
        assert_eq!(query["limit"], 20);
    }

    #[test]
    fn conditions_written_on_the_folder_itself_are_read() {
        let query = converted(json!({
            "name": "x", "formats": [".PNG"], "excludeTags": ["旧"], "maxWidth": 100,
            "path": "a\\b", "rating": 3, "shape": "panoramic-landscape"
        }))
        .unwrap();
        let mut items = query["where"]["all"].as_array().unwrap().clone();
        items.sort_by_key(ToString::to_string);
        let mut expected = vec![
            leaf("asset.extension", "is", json!(["png"])),
            json!({ "none": [{ "all": [leaf("tags", "contains", json!("旧"))] }] }),
            leaf("width", "lte", json!(100.0)),
            leaf("asset.folder", "within", json!(["导入/a/b"])),
            leaf("rating", "gte", json!(3.0)),
            leaf("media.shape", "is", json!(["panorama"])),
        ];
        expected.sort_by_key(ToString::to_string);
        assert_eq!(items, expected);
    }

    /// 少一个条件会多列出东西，所以认不出来就整个跳过。
    #[test]
    fn anything_unrecognized_skips_the_folder() {
        for rule in [
            json!({ "property": "bpm", "method": "equal", "value": 90 }),
            json!({ "property": "name", "method": "regex", "value": "a.*" }),
            json!({ "property": "folders", "value": ["不存在"] }),
            json!({ "property": "width", "method": ">=", "value": "很宽" }),
            json!({ "property": "tags", "value": [] }),
        ] {
            assert!(
                converted(json!({ "conditions": [rule] })).is_err(),
                "{rule}"
            );
        }
    }
}
