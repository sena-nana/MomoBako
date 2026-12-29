//! 按元数据浏览：在一个范围里统计字段取值、分组，再列出范围或某一组里的文件。
//!
//! 元数据按「文件、字段、值」一行一条存着，这里一次读出要用的几个字段，在内存里筛和数，
//! 每个文件不再单独查一次库。

use super::browser::{sort_selected, DirectorySorts};
use super::entry_list::members_of;
use super::field_values::*;
use super::*;

mod members;
mod profile;
pub(super) use members::{load_members, summarize};
pub(super) use profile::load_field_profile;

/// 准备好的范围：打开的库、条件和启用的类型。
struct ScopeContext {
    repo: RepositoryRecord,
    connection: Connection,
    condition: Condition,
    /// 只看一个合集时，它里面的素材；连同据此单独列出的整件文件夹。
    members: Option<(Vec<String>, WholeFolders)>,
    /// 启用的素材类型，按类型筛选和给条目写类型时用。
    kinds: Arc<AssetKinds>,
}

impl ScopeContext {
    fn open(state: &RepositoryState, scope: EntryScope) -> Result<Self, String> {
        state.ensure_initialized()?;
        let repo = state.load_repository_record(&scope.repo_id)?;
        let connection = state.open_repository_connection(&repo)?;
        let kinds = AssetKinds::load(state);
        let members = match &scope.collection_id {
            Some(collection_id) => {
                let mut whole =
                    WholeFolders::load(&connection, &repo.library, &kinds).map_err(db_error)?;
                let ids = members_of(&connection, &repo, Some(collection_id), &mut whole)?;
                Some((ids.unwrap_or_default().into_iter().collect(), whole))
            }
            None => None,
        };
        Ok(Self {
            repo,
            connection,
            condition: scope.condition,
            members,
            kinds,
        })
    }

    /// 一个条件可能命中的文件。`fields` 是条件以外还要读的字段。
    fn candidates(&self, condition: &Condition, fields: &[&str]) -> Result<Candidates, String> {
        let (connection, repo, kinds) = (&self.connection, &self.repo, &self.kinds);
        let wanted = Wanted::Fields(fields);
        match &self.members {
            Some((ids, whole)) => {
                Candidates::load_among(connection, repo, kinds, whole, condition, wanted, Some(ids))
            }
            None => Candidates::load(connection, repo, kinds, condition, wanted),
        }
        .map_err(db_error)
    }

    fn fill(
        &self,
        state: &RepositoryState,
        entries: Vec<FileBrowserEntry>,
    ) -> Result<Vec<FileBrowserEntry>, String> {
        fill_entries(state, &self.repo, &self.connection, &self.kinds, entries)
    }

    /// 满足全部条件的文件。
    fn matching(&self, fields: &[&str]) -> Result<Vec<Selected>, String> {
        Ok(self
            .candidates(&self.condition, fields)?
            .matching(&self.condition))
    }
}

/// 把条件分成两份：一份是最外层里按取值选的，每条管一个字段；一份是剩下的。
///
/// 数一个字段时只拿掉它自己最外层的条件；套在 `any`、`none` 里的留着，拿掉会改变意思。
fn split_facets(condition: &Condition) -> (Condition, Vec<&FieldCondition>) {
    let items = match condition {
        Condition::All(items) => items.all.as_slice(),
        single => std::slice::from_ref(single),
    };
    let mut own = Vec::new();
    let mut rest = Vec::new();
    for item in items {
        match item {
            Condition::Field(leaf) if leaf.op == "is" => own.push(leaf),
            item => rest.push(item.clone()),
        }
    }
    (Condition::all(rest), own)
}

/// 数这些字段要看哪些文件：满足剩下的条件，按取值选的最多只差正在数的那一个字段。
fn counted(rest: &Condition, own: &[&FieldCondition], fields: &[&str]) -> Condition {
    let without = |skipped: Option<&str>| {
        Condition::all(
            own.iter()
                .filter(|leaf| Some(canonical_field(leaf.field.trim())) != skipped)
                .map(|leaf| Condition::Field((**leaf).clone())),
        )
    };
    let keys = fields
        .iter()
        .map(|field| canonical_field(field))
        .filter(|key| {
            own.iter()
                .any(|leaf| canonical_field(leaf.field.trim()) == *key)
        })
        .collect::<HashSet<_>>();
    if keys.is_empty() {
        return rest.clone().and(without(None));
    }
    rest.clone().and(Condition::any(
        keys.into_iter().map(|key| without(Some(key))),
    ))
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

/// 数好的取值，数量多的在前；一样多时按取值，稳定排序保持 `BTreeMap` 的次序。
fn finish(tallies: BTreeMap<String, Tally>) -> Vec<FacetValue> {
    let mut values = tallies
        .into_values()
        .map(|tally| FacetValue {
            value: tally.label(),
            count: tally.count,
        })
        .collect::<Vec<_>>();
    values.sort_by_key(|value| std::cmp::Reverse(value.count));
    values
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
    let (rest, own) = split_facets(&context.condition);
    let mut candidates = context.candidates(&counted(&rest, &own, &fields), &fields)?;
    let mut items = std::mem::take(&mut candidates.items);
    items.retain(|item| candidates.verdict(&rest, item) == Verdict::Yes);
    // 每个文件不满足哪几个字段的条件；只差自己这一个字段的，仍算进这个字段的统计。
    let failing = items
        .iter()
        .map(|item| {
            own.iter()
                .filter(|leaf| {
                    let leaf = Condition::Field((**leaf).clone());
                    candidates.verdict(&leaf, item) != Verdict::Yes
                })
                .map(|leaf| canonical_field(leaf.field.trim()))
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    let facets = fields
        .into_iter()
        .map(|field| {
            let mut tallies = BTreeMap::<String, Tally>::new();
            let mut missing = 0;
            for (item, failing) in items.iter().zip(&failing) {
                if failing.iter().any(|key| *key != canonical_field(field)) {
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
            let mut values = finish(tallies);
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
fn group_keys(item: &Selected, group_by: &[String]) -> Vec<(String, FieldValue)> {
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
    items: Vec<&'a Selected>,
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
    fields.extend(request.title.as_deref());
    fields.push("durationMs");
    let items = context.matching(&fields)?;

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
        .map(|(group_id, draft)| {
            finish_group(group_id, draft, request.title.as_deref(), &request.subtitle)
        })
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
        load_entry_thumbnail_map_for_paths(&context.connection, &context.repo.library, &covers)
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

/// 组里一个字段最常见的值，和一共有几种。都没有值时为空。
fn common_value(items: &[&Selected], field: &str) -> Option<GroupFieldValue> {
    let mut tallies = BTreeMap::<String, Tally>::new();
    for item in items {
        for value in field_values(&item.asset, &item.metadata, field) {
            tallies.entry(value.key.clone()).or_default().add(value);
        }
    }
    let most = tallies.values().map(|tally| tally.count).max()?;
    let value = tallies.values().find(|tally| tally.count == most)?.label();
    Some(GroupFieldValue {
        value,
        distinct: tallies.len(),
    })
}

/// 组名：指定字段里最常见的值，没有时是第一个分组字段的。
fn group_label(tally: &Tally, items: &[&Selected], title: Option<&str>) -> String {
    let title = title.and_then(|field| common_value(items, field));
    title.map_or_else(|| tally.label(), |title| title.value)
}

fn finish_group(
    group_id: String,
    draft: GroupDraft<'_>,
    title: Option<&str>,
    subtitle: &[String],
) -> EntryGroup {
    let fields = subtitle
        .iter()
        .filter_map(|field| Some((field.clone(), common_value(&draft.items, field)?)))
        .collect();
    let extensions = draft
        .items
        .iter()
        .map(|item| item.asset.extension.to_lowercase())
        .collect::<std::collections::BTreeSet<_>>();
    // 有缩略图的先当封面，再按路径，保证每次都是同一个。
    let cover = draft
        .items
        .iter()
        .min_by_key(|item| (item.asset.thumbnail_path.is_none(), &item.asset.path));
    EntryGroup {
        group_id,
        label: group_label(&draft.label, &draft.items, title),
        count: draft.items.len(),
        total_duration_ms: draft
            .items
            .iter()
            .filter_map(|item| item.metadata.get("durationMs").and_then(json_value_to_f64))
            .filter(|duration| duration.is_finite() && *duration > 0.0)
            .map(|duration| duration as u64)
            .fold(0, u64::saturating_add),
        fields,
        extensions: extensions.into_iter().collect(),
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
    let items = if let Some((group_by, Some(group_id))) = &group {
        let mut items = context.grouped(group_by, &[group_id], &[])?;
        context.sort(&mut items, &request.sort)?;
        items
    } else {
        let mut items = context.matching(&fields)?;
        if let Some((group_by, None)) = &group {
            items.retain(|item| group_keys(item, group_by).is_empty());
        }
        let sorts =
            DirectorySorts::load(&context.connection, &context.repo.library, &request.sort)?;
        sort_selected(&mut items, &sorts);
        items
    };
    let mut entries = items
        .into_iter()
        .map(FileBrowserEntry::from)
        .collect::<Vec<_>>();

    let total_entries = entries.len();
    let offset = request.offset.unwrap_or(0).min(total_entries);
    entries.drain(..offset);
    if let Some(limit) = request.limit.filter(|limit| *limit > 0) {
        entries.truncate(limit);
    }
    let loaded_count = offset + entries.len();
    let has_more = loaded_count < total_entries;
    let entries = context.fill(state, entries)?;
    Ok(FileBrowserSnapshot {
        repo_id: context.repo.summary.repo_id.clone(),
        root_path: context.repo.summary.path.clone(),
        backend_plugin_id: context.repo.backend_record.plugin_id.clone(),
        backend_kind: context.repo.summary.backend.kind.clone(),
        cache_state: RepositoryStructureCacheState::Ready,
        indexed_at: None,
        current_path: scope_folder(&context.condition),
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

/// 给素材换成的条目补齐内容：缩略图、元数据、标签、别名、进度和主类型。成组信息看整个结果，不在这里补。
pub(super) fn fill_entries(
    state: &RepositoryState,
    repo: &RepositoryRecord,
    connection: &Connection,
    kinds: &AssetKinds,
    mut entries: Vec<FileBrowserEntry>,
) -> Result<Vec<FileBrowserEntry>, String> {
    attach_scope_thumbnails(state, repo, connection, &mut entries)?;
    let mut entries =
        attach_browser_entry_metadata(connection, &repo.library, entries).map_err(db_error)?;
    attach_thumbnail_sizes(&mut entries);
    kinds.attach(&mut entries);
    Ok(entries)
}

/// 补上缩略图：自定义的优先，路径都换成现在有效的绝对路径。
fn attach_scope_thumbnails(
    state: &RepositoryState,
    repo: &RepositoryRecord,
    connection: &Connection,
    entries: &mut [FileBrowserEntry],
) -> Result<(), String> {
    let paths = entries
        .iter()
        .map(|entry| entry.path.clone())
        .collect::<Vec<_>>();
    let mut found = file_thumbnails(state, repo, connection, &paths)?;
    for entry in entries {
        let found = found.remove(&entry.path);
        entry.thumbnail_custom = found.as_ref().is_some_and(|(_, custom)| *custom);
        entry.thumbnail_path = found.map(|(path, _)| path);
    }
    Ok(())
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
        super::progress::load_unfinished(&context.connection, &context.repo.library, limit)
            .map_err(db_error)?;
    let mut entries = Vec::with_capacity(unfinished.len());
    let mut progresses = Vec::with_capacity(unfinished.len());
    for (asset_id, progress) in unfinished {
        if let Some(asset) =
            load_asset_summary(&context.connection, &context.repo.library, &asset_id)
                .map_err(db_error)?
        {
            entries.push(FileBrowserEntry::from(asset));
            progresses.push(progress);
        }
    }
    let entries = context.fill(state, entries)?;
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
                    extensions: Vec::new(),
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
