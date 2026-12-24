//! 按元数据浏览：在一个范围里统计字段取值、分组，再列出范围或某一组里的文件。
//!
//! 元数据按「文件、字段、值」一行一条存着，这里一次读出要用的几个字段，在内存里筛和数，
//! 每个文件不再单独查一次库。

use super::browser::{sort_entries_by, DirectorySorts};
use super::field_values::*;
use super::*;

/// 范围里的一个文件，带着这次要用的字段。
struct ScopeItem {
    asset: AssetSummary,
    metadata: BTreeMap<String, serde_json::Value>,
}

/// 准备好的范围：打开的库和资源库记录。
struct ScopeContext {
    repo: RepositoryRecord,
    connection: Connection,
    /// 筛选条件，不含文件夹：文件夹是范围，条件之间取「或」时也要满足。
    filter: SmartFolderFilter,
    folder: String,
    extensions: Option<Vec<String>>,
    /// 启用的素材类型，按类型筛选和给条目写类型时用。
    kinds: Arc<AssetKinds>,
}

impl ScopeContext {
    fn open(state: &RepositoryState, scope: EntryScope) -> Result<Self, String> {
        state.ensure_initialized()?;
        let repo = state.load_repository_record(&scope.repo_id)?;
        let connection = state.open_repository_connection(
            &repo.summary.repo_id,
            &repo.summary.path,
            &repo.backend_record,
        )?;
        let mut filter = scope.filter;
        let folder = normalize_directory_path(&filter.path_prefix.take().unwrap_or_default())?;
        Ok(Self {
            repo,
            connection,
            filter: normalize_smart_folder_filter(filter),
            folder,
            extensions: normalize_optional_values(scope.extensions)
                .map(|items| items.iter().map(|item| item.to_lowercase()).collect()),
            kinds: AssetKinds::load(state),
        })
    }

    /// 范围里满足除分面以外全部条件的文件。`fields` 是筛选以外还要读的字段。
    fn load(&self, fields: &[&str]) -> Result<Vec<ScopeItem>, String> {
        let repo_id = &self.repo.summary.repo_id;
        let keys = needed_keys(&self.filter, fields);
        let mut metadata =
            load_repository_metadata(&self.connection, repo_id, keys.as_ref()).map_err(db_error)?;
        Ok(load_assets(&self.connection, repo_id)
            .map_err(db_error)?
            .into_iter()
            .filter(|asset| {
                self.folder.is_empty()
                    || asset
                        .path
                        .strip_prefix(&self.folder)
                        .is_some_and(|rest| rest.starts_with('/'))
            })
            .filter(|asset| {
                self.extensions
                    .as_ref()
                    .is_none_or(|wanted| wanted.contains(&asset.extension.to_lowercase()))
            })
            .filter_map(|asset| {
                let metadata = metadata.remove(&asset.asset_id).unwrap_or_default();
                let asset_kind = self.kinds.resolve(&asset.extension, &metadata);
                smart_folder_filter_matches_without_facets(
                    &self.repo.summary,
                    &asset,
                    &metadata,
                    asset_kind.as_deref(),
                    &self.filter,
                )
                .then_some(ScopeItem { asset, metadata })
            })
            .collect())
    }

    fn facet_filters(&self) -> &[FacetFilter] {
        self.filter.facet_filters.as_deref().unwrap_or_default()
    }

    /// 满足全部分面条件的文件。
    fn load_matching(&self, fields: &[&str]) -> Result<Vec<ScopeItem>, String> {
        let mut items = self.load(fields)?;
        items.retain(|item| {
            facet_filters_match(
                &item.asset,
                &item.metadata,
                self.filter.facet_filters.as_ref(),
            )
        });
        Ok(items)
    }
}

/// 这次要读的元数据键；全文条件要看所有字段，类型要看各插件的判定字段，都返回 `None`。
fn needed_keys(filter: &SmartFolderFilter, fields: &[&str]) -> Option<HashSet<String>> {
    let by_kind = active_kinds(filter.asset_kinds.as_ref()).is_some()
        || active_kinds(filter.exclude_asset_kinds.as_ref()).is_some();
    if filter.query.is_some() || filter.exclude_query.is_some() || by_kind {
        return None;
    }
    let mut keys = HashSet::from(["rating".to_string(), "libraryKind".to_string()]);
    keys.extend(fields.iter().map(|field| split_field(field).0.to_string()));
    keys.extend(
        smart_folder_filter_metadata_filters(filter)
            .into_iter()
            .chain(filter.exclude_metadata_filters.clone().unwrap_or_default())
            .map(|item| item.key),
    );
    for numbers in [&filter.number_filters, &filter.exclude_number_filters] {
        keys.extend(numbers.iter().flatten().map(|item| item.key.clone()));
    }
    for dates in [&filter.date_filters, &filter.exclude_date_filters] {
        keys.extend(dates.iter().flatten().map(|item| item.key.clone()));
    }
    keys.extend(
        filter
            .facet_filters
            .iter()
            .flatten()
            .map(|item| split_field(&item.key).0.to_string()),
    );
    Some(keys)
}

/// 同一个取值可能有几种大小写，用最常见的那种显示，一样多时用排在前面的。
#[derive(Default)]
struct Tally {
    count: usize,
    labels: BTreeMap<String, usize>,
}

impl Tally {
    fn add(&mut self, value: FieldValue) {
        self.count += 1;
        *self.labels.entry(value.label).or_default() += 1;
    }

    fn label(&self) -> String {
        let mut best: Option<(&String, usize)> = None;
        for (label, count) in &self.labels {
            if best.is_none_or(|(_, most)| *count > most) {
                best = Some((label, *count));
            }
        }
        best.map(|(label, _)| label.clone()).unwrap_or_default()
    }
}

/// 统计各字段的取值和数量。
///
/// 每个字段只算别的字段的条件：选了「林间」以后，艺术家一栏仍列出其他人，年份一栏只剩林间的。
pub(super) fn load_facets(
    state: &RepositoryState,
    request: FacetRequest,
) -> Result<FacetResponse, String> {
    let context = ScopeContext::open(state, request.scope)?;
    let fields = request
        .fields
        .iter()
        .map(|field| field.trim())
        .filter(|field| !field.is_empty())
        .collect::<Vec<_>>();
    let items = context.load(&fields)?;
    let filters = context.facet_filters();
    // 每个文件不满足哪几个字段的条件；只差自己这一个字段的，仍算进这个字段的统计。
    let failing = items
        .iter()
        .map(|item| {
            filters
                .iter()
                .filter(|filter| !facet_filter_matches(&item.asset, &item.metadata, filter))
                .map(|filter| filter.key.as_str())
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    let facets = fields
        .into_iter()
        .map(|field| {
            let mut tallies = BTreeMap::<String, Tally>::new();
            let mut missing = 0;
            for (item, failing) in items.iter().zip(&failing) {
                if failing.iter().any(|key| *key != field) {
                    continue;
                }
                let values = field_values(&item.asset, &item.metadata, field);
                if values.is_empty() {
                    missing += 1;
                }
                for value in values {
                    tallies.entry(value.key.clone()).or_default().add(value);
                }
            }
            let distinct = tallies.len();
            let mut values = tallies
                .into_values()
                .map(|tally| FacetValue {
                    value: tally.label(),
                    count: tally.count,
                })
                .collect::<Vec<_>>();
            // 数量多的在前；一样多时按取值，稳定排序保持 `BTreeMap` 的次序。
            values.sort_by(|left, right| right.count.cmp(&left.count));
            if let Some(limit) = request.limit.filter(|limit| *limit > 0) {
                values.truncate(limit);
            }
            Facet {
                key: field.to_string(),
                values,
                distinct,
                missing,
            }
        })
        .collect();
    Ok(FacetResponse {
        repo_id: context.repo.summary.repo_id.clone(),
        total: failing.iter().filter(|failing| failing.is_empty()).count(),
        facets,
    })
}

/// 一个文件属于哪几组。第一个字段有几个值就进几组；后面的字段没有值时留空，照样成组。
fn group_keys(item: &ScopeItem, group_by: &[String]) -> Vec<(String, FieldValue)> {
    let Some((first, rest)) = group_by.split_first() else {
        return Vec::new();
    };
    let tail = rest
        .iter()
        .map(|field| {
            field_values(&item.asset, &item.metadata, field)
                .first()
                .map(|value| value.key.clone())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>();
    field_values(&item.asset, &item.metadata, first)
        .into_iter()
        .map(|value| {
            let parts = std::iter::once(&value.key).chain(&tail).collect::<Vec<_>>();
            (serde_json::json!(parts).to_string(), value)
        })
        .collect()
}

fn checked_group_by(group_by: &[String]) -> Result<Vec<String>, String> {
    let fields = group_by
        .iter()
        .map(|field| field.trim().to_string())
        .filter(|field| !field.is_empty())
        .collect::<Vec<_>>();
    if fields.is_empty() {
        return Err("group field is required".to_string());
    }
    Ok(fields)
}

/// 正在攒的一组。
#[derive(Default)]
struct GroupDraft<'a> {
    label: Tally,
    items: Vec<&'a ScopeItem>,
}

/// 按字段分组，给出每组的名称、数量、附带字段和代表文件。
pub(super) fn load_groups(
    state: &RepositoryState,
    request: GroupRequest,
) -> Result<GroupResponse, String> {
    let context = ScopeContext::open(state, request.scope)?;
    let group_by = checked_group_by(&request.group_by)?;
    let mut fields = group_by.iter().map(String::as_str).collect::<Vec<_>>();
    fields.extend(request.subtitle.iter().map(String::as_str));
    fields.push("durationMs");
    let items = context.load_matching(&fields)?;

    let mut drafts = BTreeMap::<String, GroupDraft<'_>>::new();
    let mut missing = 0;
    for item in &items {
        let keys = group_keys(item, &group_by);
        if keys.is_empty() {
            missing += 1;
        }
        for (group_id, value) in keys {
            let draft = drafts.entry(group_id).or_default();
            draft.label.add(value);
            draft.items.push(item);
        }
    }
    let mut groups = drafts
        .into_iter()
        .map(|(group_id, draft)| finish_group(group_id, draft, &request.subtitle))
        .collect::<Vec<_>>();
    sort_groups(&mut groups, request.sort.as_ref())?;
    let total_groups = groups.len();
    let offset = request.offset.unwrap_or(0).min(total_groups);
    groups.drain(..offset);
    if let Some(limit) = request.limit.filter(|limit| *limit > 0) {
        groups.truncate(limit);
    }
    // 只给这一页的组找封面：自定义缩略图优先，其次是生成好的。
    let thumbnail_root = state.repository_thumbnail_root(&context.repo)?;
    let covers = groups
        .iter()
        .map(|group| (group.cover_path.clone(), "file".to_string()))
        .collect::<Vec<_>>();
    let custom = normalize_entry_thumbnail_map(
        &context.connection,
        &context.repo,
        &thumbnail_root,
        load_entry_thumbnail_map_for_paths(
            &context.connection,
            &context.repo.summary.repo_id,
            &covers,
        )
        .map_err(db_error)?,
    )?;
    for (group, cover) in groups.iter_mut().zip(covers) {
        if let Some(thumbnail) = custom.get(&cover) {
            group.cover_thumbnail_path = Some(thumbnail.path.clone());
        }
    }
    Ok(GroupResponse {
        repo_id: context.repo.summary.repo_id.clone(),
        groups,
        total_groups,
        total: items.len(),
        missing,
    })
}

fn finish_group(group_id: String, draft: GroupDraft<'_>, subtitle: &[String]) -> EntryGroup {
    let fields = subtitle
        .iter()
        .filter_map(|field| {
            let mut tallies = BTreeMap::<String, Tally>::new();
            for item in &draft.items {
                for value in field_values(&item.asset, &item.metadata, field) {
                    tallies.entry(value.key.clone()).or_default().add(value);
                }
            }
            let most = tallies.values().map(|tally| tally.count).max()?;
            let value = tallies.values().find(|tally| tally.count == most)?.label();
            Some((
                field.clone(),
                GroupFieldValue {
                    value,
                    distinct: tallies.len(),
                },
            ))
        })
        .collect();
    // 有缩略图的先当封面，再按路径，保证每次都是同一个。
    let cover = draft
        .items
        .iter()
        .min_by_key(|item| (item.asset.thumbnail_path.is_none(), &item.asset.path));
    EntryGroup {
        group_id,
        label: draft.label.label(),
        count: draft.items.len(),
        total_duration_ms: draft
            .items
            .iter()
            .filter_map(|item| item.metadata.get("durationMs").and_then(json_value_to_f64))
            .filter(|duration| duration.is_finite() && *duration > 0.0)
            .map(|duration| duration as u64)
            .fold(0, u64::saturating_add),
        fields,
        cover_path: cover
            .map(|item| item.asset.path.clone())
            .unwrap_or_default(),
        cover_thumbnail_path: cover.and_then(|item| item.asset.thumbnail_path.clone()),
    }
}

/// 排各组。按附带字段排时能当数字比就按数字比；没有值的总在最后；分不出先后的按名称。
fn sort_groups(groups: &mut [EntryGroup], sort: Option<&SearchSort>) -> Result<(), String> {
    use std::cmp::Ordering;
    let name = |left: &EntryGroup, right: &EntryGroup| {
        compare_text(&left.label, &right.label).then_with(|| left.group_id.cmp(&right.group_id))
    };
    let Some(sort) = sort else {
        groups.sort_by(name);
        return Ok(());
    };
    let descending = match sort.direction.trim() {
        "asc" => false,
        "desc" => true,
        other => return Err(format!("unsupported group sort direction: {other}")),
    };
    let directed = |order: Ordering| if descending { order.reverse() } else { order };
    let field = sort.field.trim();
    groups.sort_by(|left, right| {
        let order = match field {
            "name" => directed(compare_text(&left.label, &right.label)),
            "count" => directed(left.count.cmp(&right.count)),
            field => match (left.fields.get(field), right.fields.get(field)) {
                (Some(left), Some(right)) => directed(compare_text(&left.value, &right.value)),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => Ordering::Equal,
            },
        };
        order.then_with(|| name(left, right))
    });
    Ok(())
}

/// 比较两段显示文字：数字在前，按大小排；文字在后，不分大小写按字典序。
///
/// 要先分类再比。如果两边都是数字才按数字比、否则按文字比，会出现 `2 < 10 < 1a < 2` 的环，排序时会崩。
fn compare_text(left: &str, right: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    // `nan`、`inf`、`infinity` 也能解析成浮点数，但它们是名字，不是数字。
    let number = |text: &str| text.parse::<f64>().ok().filter(|value| value.is_finite());
    match (number(left), number(right)) {
        (Some(left), Some(right)) => left.total_cmp(&right),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => left.to_lowercase().cmp(&right.to_lowercase()),
    }
}

/// 列出范围或某一组里的文件，返回值和目录列表一样，文件面板可以直接用。
pub(super) fn browse_scope(
    state: &RepositoryState,
    request: ScopeEntriesRequest,
) -> Result<FileBrowserSnapshot, String> {
    let context = ScopeContext::open(state, request.scope)?;
    let group = request
        .group
        .map(|group| checked_group_by(&group.group_by).map(|fields| (fields, group.group_id)))
        .transpose()?;
    let fields = group
        .iter()
        .flat_map(|(fields, _)| fields.iter().map(String::as_str))
        .collect::<Vec<_>>();
    let mut items = context.load_matching(&fields)?;
    if let Some((group_by, group_id)) = &group {
        items.retain(|item| {
            let keys = group_keys(item, group_by);
            match group_id {
                Some(wanted) => keys.iter().any(|(key, _)| key == wanted),
                None => keys.is_empty(),
            }
        });
    }
    let sorts = DirectorySorts::load(
        &context.connection,
        &context.repo.summary.repo_id,
        &request.sort,
    )?;
    let mut entries = items
        .into_iter()
        .map(|item| scope_entry(item.asset))
        .collect::<Vec<_>>();
    sort_entries_by(&mut entries, &sorts);

    let total_entries = entries.len();
    let offset = request.offset.unwrap_or(0).min(total_entries);
    entries.drain(..offset);
    if let Some(limit) = request.limit.filter(|limit| *limit > 0) {
        entries.truncate(limit);
    }
    let loaded_count = offset + entries.len();
    let has_more = loaded_count < total_entries;
    attach_scope_thumbnails(state, &context, &mut entries)?;
    let mut entries =
        attach_browser_entry_metadata(&context.connection, &context.repo.summary.repo_id, entries)
            .map_err(db_error)?;
    attach_thumbnail_sizes(&mut entries);
    context.kinds.attach(&mut entries);
    Ok(FileBrowserSnapshot {
        repo_id: context.repo.summary.repo_id.clone(),
        root_path: context.repo.summary.path.clone(),
        backend_plugin_id: context.repo.backend_record.plugin_id.clone(),
        backend_kind: context.repo.summary.backend.kind.clone(),
        cache_state: RepositoryStructureCacheState::Ready,
        indexed_at: None,
        current_path: context.folder.clone(),
        total_entries,
        loaded_count,
        next_offset: has_more.then_some(loaded_count),
        has_more,
        sort: request.sort.first().cloned(),
        special_location: None,
        tree: None,
        entries,
    })
}

/// 补上缩略图：自定义的优先，路径都换成现在有效的绝对路径。
fn attach_scope_thumbnails(
    state: &RepositoryState,
    context: &ScopeContext,
    entries: &mut [FileBrowserEntry],
) -> Result<(), String> {
    let repo_id = &context.repo.summary.repo_id;
    let thumbnail_root = state.repository_thumbnail_root(&context.repo)?;
    let paths = entries
        .iter()
        .map(|entry| entry.path.clone())
        .collect::<Vec<_>>();
    let keys = paths
        .iter()
        .map(|path| (path.clone(), "file".to_string()))
        .collect::<Vec<_>>();
    let assets = normalize_asset_thumbnail_map(
        &context.connection,
        &context.repo,
        &thumbnail_root,
        load_asset_path_map_for_paths(&context.connection, repo_id, &paths).map_err(db_error)?,
    )?;
    let custom = normalize_entry_thumbnail_map(
        &context.connection,
        &context.repo,
        &thumbnail_root,
        load_entry_thumbnail_map_for_paths(&context.connection, repo_id, &keys)
            .map_err(db_error)?,
    )?;
    for (entry, key) in entries.iter_mut().zip(&keys) {
        entry.thumbnail_path = assets
            .get(&entry.path)
            .and_then(|record| record.thumbnail_path.clone());
        if let Some(thumbnail) = custom.get(key) {
            entry.thumbnail_path = Some(thumbnail.path.clone());
            entry.thumbnail_custom = thumbnail.custom;
        }
    }
    Ok(())
}

/// 素材换成文件条目；元数据、标签和缩略图由后面几步补上。
fn scope_entry(asset: AssetSummary) -> FileBrowserEntry {
    FileBrowserEntry {
        path: asset.path,
        name: asset.filename,
        kind: "file".to_string(),
        asset_kind: None,
        asset_group: None,
        thumbnail_size: None,
        extension: Some(asset.extension),
        size_bytes: Some(asset.size_bytes),
        size_label: Some(asset.size_label),
        modified_at: Some(asset.modified_at),
        asset_id: Some(asset.asset_id),
        status: Some(asset.status),
        thumbnail_path: None,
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

/// 「继续」列表默认给几个。每个都要查素材和缩略图，不设上限时听过很多文件的库会很慢。
const DEFAULT_CONTINUE_LIMIT: usize = 200;

/// 没看完的文件，最近打开的在前。
pub(super) fn list_continue_entries(
    state: &RepositoryState,
    request: ContinueListRequest,
) -> Result<Vec<ContinueEntry>, String> {
    let repo_id = request.repo_id.as_str();
    let limit = request
        .limit
        .filter(|limit| *limit > 0)
        .unwrap_or(DEFAULT_CONTINUE_LIMIT);
    let context = ScopeContext::open(
        state,
        EntryScope {
            repo_id: repo_id.to_string(),
            ..EntryScope::default()
        },
    )?;
    let unfinished =
        super::progress::load_unfinished(&context.connection, repo_id, limit).map_err(db_error)?;
    let mut entries = Vec::with_capacity(unfinished.len());
    let mut progresses = Vec::with_capacity(unfinished.len());
    for (asset_id, progress) in unfinished {
        if let Some(asset) =
            load_asset_summary(&context.connection, repo_id, &asset_id).map_err(db_error)?
        {
            entries.push(scope_entry(asset));
            progresses.push(progress);
        }
    }
    attach_scope_thumbnails(state, &context, &mut entries)?;
    let mut entries =
        attach_browser_entry_metadata(&context.connection, repo_id, entries).map_err(db_error)?;
    attach_thumbnail_sizes(&mut entries);
    context.kinds.attach(&mut entries);
    Ok(entries
        .into_iter()
        .zip(progresses)
        .map(|(entry, progress)| ContinueEntry { entry, progress })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cmp::Ordering;

    /// 任意三个值的次序都不成环，正反比较的结果相反。
    #[test]
    fn text_order_is_total() {
        let texts = [
            "2", "10", "1a", "123", "123a", "123 夜", "", "-1", "1e3", "nan", "inf", "Infinity",
            "夜航", "A", "a",
        ];
        for a in texts {
            for b in texts {
                assert_eq!(compare_text(a, b), compare_text(b, a).reverse(), "{a} {b}");
                for c in texts {
                    if compare_text(a, b).is_le() && compare_text(b, c).is_le() {
                        assert!(compare_text(a, c).is_le(), "{a} <= {b} <= {c}");
                    }
                }
            }
        }
        assert_eq!(compare_text("2", "10"), Ordering::Less);
        assert_eq!(compare_text("10", "1a"), Ordering::Less);
        assert_eq!(compare_text("99", "nan"), Ordering::Less);
    }

    /// 两千组数字和文字混在一起，按名称和按附带字段都能排完。
    #[test]
    fn two_thousand_mixed_groups_sort_without_panicking() {
        let mut groups = (0..2000_usize)
            .map(|index| {
                // 用一个和 2000 互质的步长打乱次序。
                let number = index * 787 % 2000;
                let label = match index % 3 {
                    0 => number.to_string(),
                    1 => format!("{number}a"),
                    _ => format!("{number} 夜"),
                };
                EntryGroup {
                    group_id: index.to_string(),
                    count: 1,
                    total_duration_ms: 0,
                    fields: BTreeMap::from([(
                        "year".to_string(),
                        GroupFieldValue {
                            value: label.clone(),
                            distinct: 1,
                        },
                    )]),
                    label,
                    cover_path: String::new(),
                    cover_thumbnail_path: None,
                }
            })
            .collect::<Vec<_>>();
        let sort = SearchSort {
            field: "year".into(),
            direction: "desc".into(),
        };
        sort_groups(&mut groups, Some(&sort)).expect("sort by field");
        sort_groups(&mut groups, None).expect("sort by name");
        assert_eq!(groups[0].label, "0");
        assert!(groups
            .windows(2)
            .all(|pair| compare_text(&pair[0].label, &pair[1].label).is_le()));
    }
}
