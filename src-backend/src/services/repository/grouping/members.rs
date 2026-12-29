//! 只拿着组的标识找成员：进组列文件、取用整组和估大小都从这里走，看到的是同一批。

use super::*;
use crate::services::repository::conditions::{field_type, FieldType};

/// 按编号读素材一次最多几件。
const ASSET_BATCH: usize = 500;

/// 一组和它的成员。
pub(in super::super) struct GroupMembers {
    /// 卡片上写的名字；组里已经没有东西时是标识里的值。
    pub(in super::super) label: String,
    /// 一共有几个成员，算上已经给了前面几组的。
    pub(in super::super) count: usize,
    pub(in super::super) items: Vec<Selected>,
}

/// 标识里各个分组字段的值，和 [`group_keys`] 写的是一回事。
fn values_of(group_id: &str) -> Result<Vec<String>, String> {
    serde_json::from_str::<Vec<String>>(group_id)
        .ok()
        .filter(|values| !values.is_empty())
        .ok_or_else(|| format!("认不出这一组：{group_id}"))
}

impl ScopeContext {
    /// 范围的条件再加上「第一个分组字段是这几组的值」，索引照它先缩到这几组，不用读整个范围。
    fn narrowed(&self, group_by: &[String], group_ids: &[&str]) -> Result<Condition, String> {
        let mut first = Vec::new();
        for group_id in group_ids {
            first.extend(values_of(group_id)?.into_iter().next());
        }
        let field = canonical_field(&group_by[0]);
        let condition = self.condition.clone();
        // 别的字段（大小、时间）的「是」不按文字比，不能拿来缩。
        Ok(match field_type(field) {
            Some(FieldType::Open | FieldType::Text) => {
                condition.and(Condition::field(field, "is", first))
            }
            _ => condition,
        })
    }

    /// 范围里属于这几组的文件。`fields` 是分组字段以外还要读的。
    ///
    /// 算法：先照缩小的条件取出可能的，再按范围自己的条件和组的标识逐件核对，所以和卡片上数的是同一批。
    pub(super) fn grouped(
        &self,
        group_by: &[String],
        group_ids: &[&str],
        fields: &[&str],
    ) -> Result<Vec<Selected>, String> {
        let narrowed = self.narrowed(group_by, group_ids)?;
        let mut wanted = group_by.iter().map(String::as_str).collect::<Vec<_>>();
        wanted.extend(fields);
        let ids = group_ids.iter().copied().collect::<HashSet<_>>();
        let mut items = self
            .candidates(&narrowed, &wanted)?
            .matching(&self.condition);
        items.retain(|item| {
            let keys = group_keys(item, group_by);
            keys.iter().any(|(key, _)| ids.contains(key.as_str()))
        });
        Ok(items)
    }

    /// 只读这几个文件的排序字段，照它排好。
    pub(super) fn sort(&self, items: &mut [Selected], sorts: &[SearchSort]) -> Result<(), String> {
        let ids = items
            .iter()
            .map(|item| item.asset.asset_id.clone())
            .collect::<Vec<_>>();
        let repo_id = &self.repo.library;
        let sorts = DirectorySorts::load_among(&self.connection, repo_id, sorts, Some(&ids))?;
        sort_selected(items, &sorts);
        Ok(())
    }
}

/// 这几组各有哪些成员：组照给的先后，组里照给的排序。同时在几组里的只算进最前面的那一组。
pub(in super::super) fn load_members(
    state: &RepositoryState,
    repo_id: &str,
    chosen: &ChosenGroups,
) -> Result<Vec<GroupMembers>, String> {
    let scope = EntryScope {
        repo_id: repo_id.to_string(),
        condition: chosen.condition.clone(),
        ..EntryScope::default()
    };
    let context = ScopeContext::open(state, scope)?;
    let group_by = checked_group_by(&chosen.group_by)?;
    let group_ids = chosen.group_ids.iter().map(String::as_str);
    let group_ids = group_ids.collect::<Vec<_>>();
    if group_ids.is_empty() {
        return Ok(Vec::new());
    }
    let title = chosen.title.as_deref();
    let fields = title.into_iter().chain(["width", "height"]);
    let mut items = context.grouped(&group_by, &group_ids, &fields.collect::<Vec<_>>())?;
    context.sort(&mut items, &chosen.sort)?;

    let mut places = HashMap::new();
    for (index, group_id) in group_ids.iter().enumerate() {
        places.entry(*group_id).or_insert(index);
    }
    let mut labels = group_ids
        .iter()
        .map(|_| Tally::default())
        .collect::<Vec<_>>();
    let mut inside = vec![Vec::new(); group_ids.len()];
    for (at, item) in items.iter().enumerate() {
        for (group_id, value) in group_keys(item, &group_by) {
            if let Some(&index) = places.get(group_id.as_str()) {
                labels[index].add(value);
                inside[index].push(at);
            }
        }
    }
    let mut groups = Vec::with_capacity(group_ids.len());
    for ((group_id, tally), inside) in group_ids.iter().zip(&labels).zip(&inside) {
        let members = inside.iter().map(|at| &items[*at]).collect::<Vec<_>>();
        let label = match members.is_empty() {
            true => values_of(group_id)?.swap_remove(0),
            false => group_label(tally, &members, title),
        };
        groups.push(GroupMembers {
            label,
            count: members.len(),
            items: Vec::new(),
        });
    }
    let mut items = items.into_iter().map(Some).collect::<Vec<_>>();
    for (group, inside) in groups.iter_mut().zip(inside) {
        group.items = inside.iter().filter_map(|at| items[*at].take()).collect();
    }
    Ok(groups)
}

/// 按编号读单独选的素材，只带宽高。
fn chosen_assets(
    state: &RepositoryState,
    request: &GroupsSummaryRequest,
) -> Result<Vec<(AssetSummary, BTreeMap<String, serde_json::Value>)>, String> {
    let scope = EntryScope {
        repo_id: request.repo_id.clone(),
        ..EntryScope::default()
    };
    let ScopeContext {
        repo,
        connection,
        kinds,
        ..
    } = ScopeContext::open(state, scope)?;
    let repo_id = &repo.library;
    let folder = normalize_directory_path(&request.folder)?;
    let whole = WholeFolders::load(&connection, repo_id, &kinds).map_err(db_error)?;
    let keys = ["width", "height"].map(str::to_string).into();
    let mut found = Vec::with_capacity(request.asset_ids.len());
    for ids in request.asset_ids.chunks(ASSET_BATCH) {
        let assets = load_scope_assets(&connection, repo_id, &whole, &folder, Some(ids))
            .map_err(db_error)?;
        let mut metadata = load_repository_metadata(&connection, repo_id, Some(&keys), Some(ids))
            .map_err(db_error)?;
        found.extend(assets.into_iter().map(|asset| {
            let metadata = metadata.remove(&asset.asset_id).unwrap_or_default();
            (asset, metadata)
        }));
    }
    Ok(found)
}

/// 选中的一共有多少文件、多大、各是什么。代表整个文件夹的按里面的文件数。
pub(in super::super) fn summarize(
    state: &RepositoryState,
    request: GroupsSummaryRequest,
) -> Result<GroupsSummary, String> {
    let mut items = match request.groups.group_ids.is_empty() {
        true => Vec::new(),
        false => load_members(state, &request.repo_id, &request.groups)?
            .into_iter()
            .flat_map(|group| group.items)
            .map(|item| (item.asset, item.metadata))
            .collect(),
    };
    if !request.asset_ids.is_empty() {
        items.extend(chosen_assets(state, &request)?);
    }
    let mut counted = HashSet::new();
    let mut shapes = BTreeMap::<(bool, String, u32, u32), (usize, u64)>::new();
    let (mut files, mut bytes) = (0, 0);
    for (asset, metadata) in &items {
        if !counted.insert(asset.asset_id.as_str()) {
            continue;
        }
        let size = u64::try_from(asset.size_bytes).unwrap_or(0);
        let folder = asset.work_folder.as_ref();
        let count = folder.map_or(1, |folder| folder.file_count);
        let pixels = |key: &str| {
            let value = metadata.get(key).and_then(json_value_to_f64);
            value.map_or(0, |value| value as u32)
        };
        let key = match folder {
            Some(_) => (true, String::new(), 0, 0),
            None => (
                false,
                asset.extension.to_lowercase(),
                pixels("width"),
                pixels("height"),
            ),
        };
        let shape = shapes.entry(key).or_default();
        shape.0 += count;
        shape.1 += size;
        files += count;
        bytes += size;
    }
    let shapes = shapes
        .into_iter()
        .map(
            |((folder, extension, width, height), (files, bytes))| GroupShape {
                extension,
                folder,
                width,
                height,
                files,
                bytes,
            },
        )
        .collect();
    Ok(GroupsSummary {
        files,
        bytes,
        shapes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::repository::test_support::{
        create_repository_without_initial_sync, create_test_state, put_test_metadata,
    };

    /// 只读这几组的，不读整个库；排序也只读它们的值。
    #[test]
    fn only_the_chosen_groups_are_read() {
        let (state, root, repo_root, _) = create_test_state("group-members");
        for index in 0..60 {
            fs::write(repo_root.join(format!("{index:02}.mp3")), b"x").unwrap();
        }
        let repo_id = create_repository_without_initial_sync(&state, &repo_root);
        let sync = SyncRequest {
            repo_id: repo_id.clone(),
        };
        state.sync_repository(sync).unwrap();
        let scope = EntryScope {
            repo_id: repo_id.clone(),
            ..EntryScope::default()
        };
        let context = ScopeContext::open(&state, scope).unwrap();
        let connection = &context.connection;
        let assets =
            super::super::read_model::load_assets(connection, &context.repo.library, None).unwrap();
        for (index, asset) in assets.iter().enumerate() {
            let album = serde_json::json!(format!("专辑{}", index % 20));
            put_test_metadata(connection, &asset.asset_id, "album", &album).unwrap();
        }
        let group_by = ["album".to_string()];
        let ids = [r#"["专辑3"]"#, r#"["专辑7"]"#];
        let narrowed = context.narrowed(&group_by, &ids).unwrap();
        let read = || {
            let candidates = context.candidates(&narrowed, &["album"]).unwrap();
            candidates.items.len()
        };
        // 索引在后台建，建好以前会多读，不会少给。
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while read() != 6 && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(read(), 6);
        assert_eq!(context.grouped(&group_by, &ids, &[]).unwrap().len(), 6);
        assert!(context.grouped(&group_by, &["不是标识"], &[]).is_err());
        drop(context);
        let _ = fs::remove_dir_all(root);
    }
}
