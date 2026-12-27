//! 导出时带上的标签、评分和来源：写成一份 `素材信息.json`，每个文件一条。

use super::*;

pub(super) const FILE_NAME: &str = "素材信息.json";

/// 一次查多少个文件。
const BATCH: usize = 500;

/// 写出这些文件各自的信息。压缩包里的和还没收进库的只有名字。
///
/// `files` 是在资源库里的路径和导出以后的路径。
pub(super) fn describe(
    state: &RepositoryState,
    repo: &RepositoryRecord,
    files: &[(String, String)],
) -> Result<Vec<u8>, String> {
    let summary = &repo.summary;
    let connection =
        state.open_repository_connection(&summary.repo_id, &summary.path, &repo.backend_record)?;
    let mut entries = Vec::with_capacity(files.len());
    for batch in files.chunks(BATCH) {
        let sources = batch
            .iter()
            .map(|(source, _)| source.clone())
            .collect::<Vec<_>>();
        let assets = state.asset_ids_at(&summary.repo_id, &sources)?;
        let ids = assets.values().cloned().collect::<Vec<_>>();
        let metadata = load_metadata_maps_for_assets(&connection, &ids).map_err(db_error)?;
        let tags = load_tags_for_assets(&connection, &ids).map_err(db_error)?;
        for (source, file) in batch {
            let mut entry = serde_json::json!({ "file": file, "path": source });
            if let Some(asset_id) = assets.get(source) {
                let known = metadata.get(asset_id);
                let value = |key: &str| known.and_then(|known| known.get(key)).cloned();
                entry["tags"] = serde_json::json!(tags.get(asset_id).cloned().unwrap_or_default());
                let kept = [
                    ("title", "title"),
                    ("rating", "rating"),
                    ("comment", "note"),
                    ("sourceUrl", "sourceUrl"),
                ];
                for (key, name) in kept {
                    let filled = value(key).filter(|value| {
                        !value.is_null() && value.as_str().is_none_or(|text| !text.is_empty())
                    });
                    if let Some(value) = filled {
                        entry[name] = value;
                    }
                }
            }
            entries.push(entry);
        }
    }
    let document = serde_json::json!({ "library": summary.name, "files": entries });
    serde_json::to_vec_pretty(&document).map_err(json_error)
}
