//! 按条件挑素材：搜索、智能文件夹、分面、分组和范围列表都从这里取。

use super::super::browser::{sort_selected, DirectorySorts};
use super::super::field_values::split_field;
use super::super::progress::{load_stored_progress, StoredProgress};
use super::super::search_index;
use super::*;

/// 挑中的一件素材，带着元数据和类型。
pub(in super::super) struct Selected {
    pub(in super::super) asset: AssetSummary,
    pub(in super::super) metadata: BTreeMap<String, serde_json::Value>,
    pub(in super::super) kind: Option<String>,
    progress: Option<StoredProgress>,
}

/// 除了条件要用的，还要读哪些元数据。
pub(in super::super) enum Wanted<'a> {
    /// 全部，要把素材列出来时用。
    Everything,
    /// 只要这几个字段，统计和分组用。
    Fields(&'a [&'a str]),
}

/// 一个资源库里要看的素材，还没有按条件筛。
pub(in super::super) struct Candidates {
    repo_name: String,
    kinds: Arc<AssetKinds>,
    pub(in super::super) items: Vec<Selected>,
}

impl Candidates {
    /// 取出条件可能命中的素材：先用索引缩小范围，只读这些的内容。条件把范围限在一个文件夹里时，等于人走进了那个文件夹。
    pub(in super::super) fn load(
        connection: &Connection,
        repo: &RepositorySummary,
        kinds: &Arc<AssetKinds>,
        condition: &Condition,
        wanted: Wanted<'_>,
    ) -> Result<Self, rusqlite::Error> {
        let whole = WholeFolders::load(connection, &repo.repo_id, kinds)?;
        let mut only = search_index::candidates(connection, repo, kinds, condition)?;
        if let Some(only) = &mut only {
            // 主文件对外的名字和大小是整个文件夹的，索引里没有，总要看一眼。
            only.extend(whole.lead_ids().cloned());
        }
        Self::load_among(
            connection,
            repo,
            kinds,
            &whole,
            condition,
            wanted,
            only.as_deref(),
        )
    }

    /// 读出这些素材（`None` 是整个库）判断条件和展示要用的内容。
    pub(in super::super) fn load_among(
        connection: &Connection,
        repo: &RepositorySummary,
        kinds: &Arc<AssetKinds>,
        whole: &WholeFolders,
        condition: &Condition,
        wanted: Wanted<'_>,
        only: Option<&[String]>,
    ) -> Result<Self, rusqlite::Error> {
        let repo_id = &repo.repo_id;
        let keys = needed_keys(condition, &wanted);
        let mut metadata = load_repository_metadata(connection, repo_id, keys.as_ref(), only)?;
        let mut progress = HashMap::new();
        let progressed = |field: &str| field.starts_with("progress.");
        let listed = matches!(&wanted, Wanted::Fields(fields) if fields.iter().any(|field| progressed(field)));
        if listed || uses(condition, progressed) {
            progress = load_stored_progress(connection, repo_id, only)?;
        }
        let scope = scope_folder(condition);
        let items = load_scope_assets(connection, repo_id, whole, &scope, only)?
            .into_iter()
            .filter(|asset| asset.status != "deleted")
            .map(|asset| {
                let metadata = metadata.remove(&asset.asset_id).unwrap_or_default();
                Selected {
                    kind: kinds.resolve(&asset.extension, &metadata),
                    progress: progress.remove(&asset.asset_id),
                    asset,
                    metadata,
                }
            })
            .collect();
        Ok(Self {
            repo_name: repo.name.clone(),
            kinds: kinds.clone(),
            items,
        })
    }

    pub(in super::super) fn verdict(&self, condition: &Condition, item: &Selected) -> Verdict {
        evaluate(condition, &self.subject(item))
    }

    pub(in super::super) fn subject<'a>(&'a self, item: &'a Selected) -> Subject<'a> {
        Subject {
            repo_name: &self.repo_name,
            asset: &item.asset,
            metadata: &item.metadata,
            kind: item.kind.as_deref(),
            progress: item.progress.as_ref(),
            dimensions: self.kinds.dimensions(item.kind.as_deref()),
        }
    }

    /// 只留下明确满足的。
    pub(in super::super) fn matching(mut self, condition: &Condition) -> Vec<Selected> {
        let mut items = std::mem::take(&mut self.items);
        items.retain(|item| self.verdict(condition, item) == Verdict::Yes);
        items
    }
}

/// 执行一次查询：挑出来，排好。条数由调用方在成组以后再截，成组的数量才是全部的。
pub(in super::super) fn select_assets(
    connection: &Connection,
    repo: &RepositorySummary,
    kinds: &Arc<AssetKinds>,
    query: &EntryQuery,
) -> Result<Vec<Selected>, String> {
    let sorts = DirectorySorts::load(connection, &repo.repo_id, &query.sort)?;
    let mut selected = Candidates::load(
        connection,
        repo,
        kinds,
        &query.condition,
        Wanted::Everything,
    )
    .map_err(db_error)?
    .matching(&query.condition);
    sort_selected(&mut selected, &sorts);
    Ok(selected)
}

/// 条件里有没有哪个叶子的字段满足 `test`。
fn uses(condition: &Condition, test: impl Fn(&str) -> bool) -> bool {
    let mut found = false;
    condition.each_field(&mut |leaf| found |= test(leaf.field.trim()));
    found
}

/// 这次要读的元数据键。全文要看所有字段，类型要看各插件的判定字段，形状跟着类型走，都返回 `None`。
fn needed_keys(condition: &Condition, wanted: &Wanted<'_>) -> Option<HashSet<String>> {
    let Wanted::Fields(fields) = wanted else {
        return None;
    };
    let whole = |field: &str| {
        matches!(
            field,
            "asset.text" | "asset.kind" | "media.shape" | "media.ratio"
        )
    };
    if uses(condition, whole) || fields.iter().any(|field| whole(field)) {
        return None;
    }
    let mut keys = HashSet::from(["rating".to_string(), "libraryKind".to_string()]);
    let mut need = |field: &str| match field.trim() {
        "media.color" => keys.extend(["color", "palette", "thumbnailPalette"].map(str::to_string)),
        field => {
            keys.insert(split_field(field).0.to_string());
        }
    };
    fields.iter().for_each(|field| need(field));
    condition.each_field(&mut |leaf| need(&leaf.field));
    Some(keys)
}

/// 最外层的条件把范围限在哪个文件夹；有几个时取最里面的，没有时是整个库。
pub(in super::super) fn scope_folder(condition: &Condition) -> String {
    match condition {
        Condition::All(items) => items
            .all
            .iter()
            .map(scope_folder)
            .max_by_key(String::len)
            .unwrap_or_default(),
        Condition::Field(leaf) if leaf.field.trim() == "asset.folder" && leaf.op == "within" => {
            let folder = match &leaf.value {
                serde_json::Value::Array(items) if items.len() == 1 => items[0].as_str(),
                value => value.as_str(),
            };
            normalize_directory_path(folder.unwrap_or_default()).unwrap_or_default()
        }
        _ => String::new(),
    }
}

impl From<AssetSummary> for FileBrowserEntry {
    /// 素材换成文件条目。元数据、类型、别名和成组信息由调用方补上。
    fn from(asset: AssetSummary) -> Self {
        Self {
            path: asset.path,
            name: asset.filename,
            kind: "file".to_string(),
            asset_kind: None,
            asset_group: None,
            work_folder: asset.work_folder,
            thumbnail_size: None,
            extension: Some(asset.extension),
            size_bytes: Some(asset.size_bytes),
            size_label: Some(asset.size_label),
            modified_at: Some(asset.modified_at),
            asset_id: Some(asset.asset_id),
            status: Some(asset.status),
            thumbnail_path: asset.thumbnail_path,
            thumbnail_custom: false,
            hardlink_group_id: asset.hardlink_group_id,
            hardlink_state: asset.hardlink_state,
            tags: asset.tags,
            alias_paths: Vec::new(),
            folder_metadata: None,
            metadata: BTreeMap::new(),
            is_virtual: asset.is_virtual,
            provider_id: asset.provider_id,
            provider_item_id: asset.provider_item_id,
            source_payload: asset.source_payload,
            local_absolute_path: asset.local_absolute_path,
        }
    }
}

impl From<Selected> for FileBrowserEntry {
    fn from(item: Selected) -> Self {
        Self {
            asset_kind: item.kind,
            metadata: item.metadata,
            ..Self::from(item.asset)
        }
    }
}

impl Selected {
    pub(in super::super) fn into_hit(self, repo: &RepositorySummary) -> SearchHit {
        let asset = self.asset;
        SearchHit {
            repo_id: repo.repo_id.clone(),
            repo_name: repo.name.clone(),
            asset_id: asset.asset_id,
            asset_kind: self.kind,
            asset_group: None,
            work_folder: asset.work_folder,
            path: asset.path,
            filename: asset.filename,
            status: asset.status,
            tags: asset.tags,
            metadata: self.metadata,
            is_virtual: asset.is_virtual,
            provider_id: asset.provider_id,
            provider_item_id: asset.provider_item_id,
            source_payload: asset.source_payload,
            local_absolute_path: asset.local_absolute_path,
            thumbnail_path: asset.thumbnail_path,
        }
    }
}
