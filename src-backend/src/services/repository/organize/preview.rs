//! 预览：给每个文件算出新位置，分成会移动、冲突、缺字段和不用动。只读，不改磁盘和数据库。

use super::disk::DiskIndex;
use super::template::{pad_number, Template};
use super::*;
use crate::services::repository::browser::changed_paths;
use crate::services::repository::field_values::field_values;
use crate::services::repository::operation::{file_stamp, folded, SOURCE_GONE, TARGET_TAKEN};

/// 预览入口。
pub(in super::super) fn preview_organize(
    state: &RepositoryState,
    request: OrganizePreviewRequest,
) -> Result<OrganizePreviewResponse, String> {
    let (repo, connection) = open_organizable(state, &request.repo_id)?;
    let template = Template::parse(&request.template)?;
    let kinds = AssetKinds::load(state);
    let mut items = preview_items(&repo, &connection, &template, &request.paths, &kinds)?;
    let changed = changed_paths(&connection, &request.repo_id, &request.expected)?;
    for item in &mut items {
        if changed.contains(&item.path) {
            conflict(item, "这个文件已经变了，重新选一次".to_string());
        }
    }
    Ok(OrganizePreviewResponse {
        repo_id: request.repo_id,
        items,
    })
}

/// 逐个算新位置，再一起判断撞不撞。
///
/// 算法：
/// 1. 按字段拼出路径，文件夹对到磁盘上已有的写法；
/// 2. 两个文件的新位置一样（不分大小写），或者一个的新位置是另一个路上的文件夹，都算冲突；
/// 3. 新位置上已经有别的文件时，那个文件这次也会移走才行。它不移走就算冲突，而它变成冲突以后，
///    等着它的位置的文件也跟着冲突，一直传到没有变化。
pub(super) fn preview_items(
    repo: &RepositoryRecord,
    connection: &Connection,
    template: &Template,
    paths: &[String],
    kinds: &AssetKinds,
) -> Result<Vec<OrganizePreviewItem>, String> {
    let root = PathBuf::from(&repo.summary.path);
    let mut disk = DiskIndex::new(&root)?;
    let repo_id = &repo.summary.repo_id;
    let keys = template
        .fields()
        .into_iter()
        .map(|field| field_values::split_field(field).0.to_string())
        .collect::<HashSet<_>>();
    let metadata =
        load_repository_metadata(connection, repo_id, Some(&keys), None).map_err(db_error)?;
    let assets = load_assets(connection, repo_id, None)
        .map_err(db_error)?
        .into_iter()
        .map(|asset| (asset.path.clone(), asset))
        .collect::<HashMap<_, _>>();

    let whole = WholeFolders::load(connection, repo_id, kinds).map_err(db_error)?;
    let mut seen = HashSet::new();
    let mut items = Vec::new();
    // 占着新位置的那些文件，下标和 `items` 对应。
    let mut occupants = Vec::<Vec<String>>::new();
    for raw in paths {
        let path = normalize_entry_path(raw)?;
        if !seen.insert(path.clone()) {
            continue;
        }
        let (mut item, taken_by) = preview_one(
            &root,
            &mut disk,
            template,
            &path,
            assets.get(&path),
            &metadata,
        )?;
        // 当成一件的文件夹里的文件谁也离不开谁，挪走一个别的就用不了了。
        if let Some(folder) = whole.holding(&path) {
            conflict(&mut item, format!("「{folder}」是一个整体，整理不拆开它"));
        }
        items.push(item);
        occupants.push(taken_by);
    }
    mark_shared_targets(&mut items);
    mark_taken_targets(&mut items, &occupants);
    Ok(items)
}

/// 一个文件的新位置，和现在占着那个位置的别的文件。
fn preview_one(
    root: &Path,
    disk: &mut DiskIndex,
    template: &Template,
    path: &str,
    asset: Option<&AssetSummary>,
    metadata: &HashMap<String, BTreeMap<String, serde_json::Value>>,
) -> Result<(OrganizePreviewItem, Vec<String>), String> {
    let mut item = OrganizePreviewItem {
        path: path.to_string(),
        status: OrganizePreviewStatus::Conflict,
        to_path: None,
        missing_fields: Vec::new(),
        reason: None,
        size_bytes: 0,
        modified_at: String::new(),
    };
    match file_stamp(&root.join(path)) {
        Ok((size, modified)) => {
            item.size_bytes = size;
            item.modified_at = modified;
        }
        Err(_) => {
            item.reason = Some(SOURCE_GONE.to_string());
            return Ok((item, Vec::new()));
        }
    }
    let Some(asset) = asset else {
        item.reason = Some("文件还没有同步进资源库".to_string());
        return Ok((item, Vec::new()));
    };
    let empty = BTreeMap::new();
    let metadata = metadata.get(&asset.asset_id).unwrap_or(&empty);
    let extension = Path::new(path)
        .extension()
        .map(|value| value.to_string_lossy().to_string());
    let names = match template.render(
        |field| field_text(asset, metadata, field),
        extension.as_deref(),
    ) {
        Ok(names) => names,
        Err(missing) => {
            item.status = OrganizePreviewStatus::Missing;
            item.missing_fields = missing;
            return Ok((item, Vec::new()));
        }
    };
    let (name, folders) = names.split_last().ok_or("还没有写新位置")?;
    let folder = match disk.resolve_folder(folders) {
        Ok(folder) => folder,
        Err(reason) => {
            item.to_path = Some(names.join("/"));
            item.reason = Some(reason);
            return Ok((item, Vec::new()));
        }
    };
    let target = join_relative_path(&folder, name);
    item.status = if target == path {
        OrganizePreviewStatus::Unchanged
    } else {
        OrganizePreviewStatus::Move
    };
    item.to_path = Some(target);
    let taken_by = disk
        .occupants(&folder, name)?
        .into_iter()
        .filter(|occupant| occupant != path)
        .collect();
    Ok((item, taken_by))
}

/// 一个字段写进路径的文字：列表取第一个，年份只留年，编号补零。
fn field_text(
    asset: &AssetSummary,
    metadata: &BTreeMap<String, serde_json::Value>,
    field: &str,
) -> Option<String> {
    let stem = || {
        Path::new(&asset.path)
            .file_stem()
            .map(|stem| stem.to_string_lossy().to_string())
    };
    let first = |field: &str| {
        field_values(asset, metadata, field)
            .into_iter()
            .next()
            .map(|value| value.label)
    };
    match field {
        "name" => stem(),
        // 没有标题的文件，资源库拿整个文件名当标题，扩展名不能写两遍。
        "title" => first(field).and_then(|title| {
            if title == asset.filename {
                stem()
            } else {
                Some(title)
            }
        }),
        "year" => first("year:year").or_else(|| first(field)),
        field if field.ends_with("Number") => first(field).map(|value| pad_number(&value)),
        field => first(field),
    }
}

fn conflict(item: &mut OrganizePreviewItem, reason: String) {
    item.status = OrganizePreviewStatus::Conflict;
    item.reason = Some(reason);
}

/// 几个文件移到同一处，或者一个文件的新位置正好是别的文件要用的文件夹：都标成冲突，由用户决定。
fn mark_shared_targets(items: &mut [OrganizePreviewItem]) {
    let mut by_target = HashMap::<String, Vec<usize>>::new();
    for (index, item) in items.iter().enumerate() {
        if let (OrganizePreviewStatus::Move, Some(target)) = (item.status, &item.to_path) {
            by_target.entry(folded(target)).or_default().push(index);
        }
    }
    let mut reasons = Vec::new();
    for (target, indexes) in &by_target {
        if let [first, second, ..] = indexes.as_slice() {
            for index in indexes {
                let other = if index == first { second } else { first };
                reasons.push((
                    *index,
                    format!("和「{}」移到同一个位置", items[*other].path),
                ));
            }
        }
        let mut parent = parent_relative_path(target);
        while !parent.is_empty() {
            if let Some(blocker) = by_target.get(&parent) {
                for index in indexes {
                    let path = &items[blocker[0]].path;
                    reasons.push((*index, format!("「{path}」会占住这个文件夹的名字")));
                }
            }
            parent = parent_relative_path(&parent);
        }
    }
    for (index, reason) in reasons {
        conflict(&mut items[index], reason);
    }
}

/// 新位置上有别的文件，而它这次不移走，就算冲突；冲突会顺着「等位置」的关系传下去。
fn mark_taken_targets(items: &mut [OrganizePreviewItem], occupants: &[Vec<String>]) {
    let index_of = items
        .iter()
        .enumerate()
        .map(|(index, item)| (item.path.clone(), index))
        .collect::<HashMap<_, _>>();
    let mut waiting = HashMap::<usize, Vec<usize>>::new();
    let mut blocked = VecDeque::new();
    for (index, taken_by) in occupants.iter().enumerate() {
        for occupant in taken_by {
            match index_of.get(occupant) {
                Some(other) => waiting.entry(*other).or_default().push(index),
                None => blocked.push_back(index),
            }
        }
    }
    for (index, item) in items.iter().enumerate() {
        if item.status != OrganizePreviewStatus::Move {
            blocked.extend(waiting.remove(&index).unwrap_or_default());
        }
    }
    while let Some(index) = blocked.pop_front() {
        if items[index].status == OrganizePreviewStatus::Move {
            conflict(&mut items[index], TARGET_TAKEN.to_string());
            blocked.extend(waiting.remove(&index).unwrap_or_default());
        }
    }
}
