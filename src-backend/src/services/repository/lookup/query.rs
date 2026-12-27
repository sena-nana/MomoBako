//! 从素材的元数据里取出能交给联网源的字段值。这里是「不发路径和文件名」的把关处。

use super::super::*;
use super::{Answer, LookupProvider};
use crate::services::repository::read_model::*;

/// 一个素材能问什么。
pub(super) enum Query {
    /// 交给插件的 `{ query, match }`。
    Ready(serde_json::Value),
    /// 不用问就有结局。
    Settled(Answer),
}

/// 按清单列的字段取值。只读元数据表，路径和文件名只拿来排除，不进返回值。
pub(super) fn build_query(
    connection: &mut Connection,
    repo_id: &LibraryKey,
    asset_id: &str,
    provider: &LookupProvider,
    kinds: &AssetKinds,
) -> Result<Query, String> {
    let tx = connection.transaction().map_err(db_error)?;
    let summary = load_asset_summary_from_transaction(&tx, repo_id, asset_id)
        .map_err(db_error)?
        .ok_or_else(|| format!("asset not found: {asset_id}"))?;
    let entries = load_metadata_entries(&tx, asset_id).map_err(db_error)?;
    let origins = load_origins(&tx, asset_id).map_err(db_error)?;
    let metadata = entries
        .iter()
        .map(|entry| (entry.key.clone(), entry.value.clone()))
        .collect();
    let kind = kinds.resolve(&summary.extension, &metadata);
    if !lookup_provider_serves(provider, kind.as_deref()) {
        return Ok(Query::Settled(Answer::Unsupported));
    }
    let pick = |keys: &[String]| {
        keys.iter()
            .filter_map(|key| {
                let entry = entries.iter().find(|entry| &entry.key == key)?;
                let filled_by = origins.get(key).map(String::as_str);
                let value = sendable(entry, filled_by, &summary)?;
                Some((key.clone(), value))
            })
            .collect::<BTreeMap<_, _>>()
    };
    let query = pick(&provider.query_fields);
    let lacks_required = provider
        .required_fields
        .iter()
        .any(|key| !query.contains_key(key));
    if query.is_empty() || lacks_required {
        return Ok(Query::Settled(Answer::MissingFields));
    }
    Ok(Query::Ready(serde_json::json!({
        "query": query,
        "match": pick(&provider.match_fields),
    })))
}

/// 一个字段能交出去的值：文字去掉首尾空白，数字原样，几个名字的列表连成一条；空的、别的类型不交。
///
/// 导入时标题种成了文件名，所以：
/// - 任何字段的文字等于完整文件名或相对路径，都不交；
/// - 来源记着是文件名（[`FILENAME_ORIGIN`]）的标题不交，不看它等不等于现在的文件名：文件改过名，种下的旧文件名不会
///   跟着变；
/// - 带着这个文件的扩展名的标题也是文件名，不交：旧库里没记来源的、用户自己抄了一遍的。
fn sendable(
    entry: &MetadataEntry,
    filled_by: Option<&str>,
    summary: &AssetSummary,
) -> Option<serde_json::Value> {
    let text = match &entry.value {
        serde_json::Value::Number(number) => return Some(number.clone().into()),
        serde_json::Value::String(text) => text.trim().to_string(),
        serde_json::Value::Array(items) => items
            .iter()
            .filter_map(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|item| !item.is_empty())
            .collect::<Vec<_>>()
            .join(", "),
        _ => return None,
    };
    let filename = summary.filename.trim();
    let extension = summary.extension.trim_start_matches('.').to_lowercase();
    let seeded = entry.key == "title"
        && (filled_by == Some(FILENAME_ORIGIN)
            || (!extension.is_empty() && text.to_lowercase().ends_with(&format!(".{extension}"))));
    if text.is_empty() || text == filename || text == summary.path || seeded {
        return None;
    }
    Some(text.into())
}
