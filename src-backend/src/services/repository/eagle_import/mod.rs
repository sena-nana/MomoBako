//! EagleLibrary 原生导入共享模块。
//!
//! 导入分两半：`planner` 把 Eagle 的 JSON 读成计划，文件交给收集口放进资源库，`write` 写文件以外的东西。
//! `source_adapter` 另供 `source-eagle-library` 插件读取 Eagle 资源库结构。

use self::plan::{flatten_folder_nodes, warning, AssetPlan, ConversionPlan};
use self::planner::build_conversion_plan;
use super::gather::{
    take_away, Collector, Gather, Job, Libraries, Original, Placed, Sentence, Source, Wanted,
};
use super::*;
use std::collections::BTreeMap;

pub(super) mod fields;
pub(super) mod plan;
pub(super) mod planner;
pub(super) mod repository_objects;
pub(super) mod smart_folder;
pub mod source_adapter;
mod write;

/// 把 EagleLibrary 合并进当前仓库。由长任务 `momobako.eagle.import` 调用。
///
/// 素材和别处来的一样过一遍收集口：库里有的只并标签和来历，重名加序号，全部算一件操作，能撤。标签组、智能文件夹、
/// 快捷入口这些不归操作记录管。`move` 只在核对过库里那份内容一样以后，才删掉 Eagle 那边的。
pub(crate) fn import_eagle_library(
    gather: &Gather<'_>,
    request: EagleLibraryImportRequest,
) -> Result<EagleLibraryImportResponse, String> {
    let state = gather.state;
    state.ensure_initialized()?;
    let repo = state.load_repository_record(&request.repo_id)?;
    let root = PathBuf::from(&repo.summary.path);
    let parent = normalize_directory_path(request.parent_path.as_deref().unwrap_or_default())?;
    let library_root = canonicalize_local_path(Path::new(request.library_path.trim()))?;
    validate_eagle_library_root(&library_root)?;
    let moving = match request.mode.trim() {
        "copy" => false,
        "move" => true,
        mode => return Err(format!("unsupported eagle import mode: {mode}")),
    };

    if let Some(name) = Libraries::load(state)?
        .nested_with(&library_root)
        .filter(|_| moving)
    {
        // 移走删掉的会是资源库自己的文件。
        return Err(format!(
            "这个 Eagle 资源库和资源库「{name}」套在一起，只能复制，不能移动"
        ));
    }

    let mut plan = build_conversion_plan(&library_root, &request.repo_id, &parent)?;
    let mut warnings = std::mem::take(&mut plan.warnings);
    let folders = flatten_folder_nodes(&plan.folder_nodes);
    let folders = folders.into_iter().map(|folder| folder.path);
    let folders = folders.collect::<Vec<_>>();
    for folder in &folders {
        let target = resolve_repository_relative_path(&root, folder)?;
        if target.exists() && !target.is_dir() {
            return Err(format!("target already exists: {folder}"));
        }
    }
    let wanted = plan.assets.iter().enumerate();
    let wanted = wanted
        .map(|(index, asset)| wanted_for(index, asset, moving))
        .collect::<Result<Vec<_>, _>>()?;

    let mut summary = EagleLibraryImportSummary::default();
    let mut aside = Vec::new();
    let response = gather.run_job(Job {
        folders: folders.clone(),
        // 同一个 Eagle 库里内容一样的两件是用户自己留着的，照样都收。
        keep_twins: true,
        after: Some(Box::new(|operation, placed, duplicates| {
            let write = Write {
                operation,
                plan: &plan,
                placed,
                duplicates,
                thumbnail_root: state.repository_thumbnail_root(&repo)?,
            };
            summary = write.run(&mut aside)?;
            Ok(())
        })),
        ..Job::new(
            &request.repo_id,
            &parent,
            wanted,
            Collector {
                origin: state.desktop_origin(),
                kind: OperationKind::Import,
                code: "eagle".to_string(),
                sentence: Sentence::counted("从 Eagle 资源库收进来"),
                note: None,
            },
        )
    })?;
    warnings.append(&mut aside);
    for failure in &response.failed {
        let asset = &plan.assets[failure.index];
        warnings.push(
            warning("notCollected")
                .with_asset_id(&asset.eagle_asset_id)
                .with_reason(&failure.reason)
                .into(),
        );
    }
    if moving {
        // 核对要把两边从头读一遍，不占写锁。
        move_away(gather, &root, &plan, &response, &mut warnings);
    }

    let snapshot = state.load_file_browser(FileBrowserRequest {
        repo_id: request.repo_id,
        directory_path: Some(parent),
        include_tree: Some(true),
        special_location: None,
        offset: None,
        limit: None,
        sort: None,
    })?;
    Ok(EagleLibraryImportResponse {
        snapshot,
        summary,
        warnings,
    })
}

/// 校验 EagleLibrary 目录结构。
fn validate_eagle_library_root(library_root: &Path) -> Result<(), String> {
    if !library_root.is_dir() {
        return Err(format!(
            "Eagle library is not a directory: {}",
            library_root.to_string_lossy()
        ));
    }
    for required in ["metadata.json", "images"] {
        if !library_root.join(required).exists() {
            return Err(format!("invalid EagleLibrary, missing: {required}"));
        }
    }
    Ok(())
}

fn wanted_for(index: usize, asset: &AssetPlan, moving: bool) -> Result<Wanted, String> {
    let source = Source::Local {
        path: asset.source_file.clone(),
        link: moving,
    };
    let mut places = asset.memberships.iter();
    let primary = places.next().ok_or_else(|| {
        format!(
            "Eagle asset has no target memberships: {}",
            asset.eagle_asset_id
        )
    })?;
    let places = places.map(|place| (place.target_relative_dir.clone(), asset.filename.clone()));
    Ok(Wanted {
        name: Some(asset.filename.clone()),
        metadata: metadata_for(asset),
        origins: origins_for(asset),
        tags: asset.tags.clone(),
        companions: places.collect(),
        trashed: asset.is_deleted,
        ..Wanted::new(index, source, &primary.target_relative_dir)
    })
}

/// 放好文件以后写其余的。
struct Write<'w, 'o, 'a> {
    operation: &'o mut Operation<'a>,
    plan: &'w ConversionPlan,
    placed: &'w [Placed],
    duplicates: &'w [GatherDuplicate],
    thumbnail_root: PathBuf,
}

impl Write<'_, '_, '_> {
    fn run(
        self,
        warnings: &mut Vec<EagleLibraryImportWarning>,
    ) -> Result<EagleLibraryImportSummary, String> {
        let plan = self.plan;
        let repo = self.operation.repo().clone();
        let repo_id = &repo.summary.repo_id;
        let now = now_rfc3339();
        // 计划里的位置 → 真正放的位置：重名的加了序号，库里有了的指到那一件。
        let mut landed = HashMap::new();
        let places = self.placed.iter().map(|one| (one.index, &one.path));
        for (index, path) in places.chain(self.duplicates.iter().map(|one| (one.index, &one.path)))
        {
            if let Some(place) = plan.assets[index].memberships.first() {
                landed.insert(place.target_relative_path.as_str(), path.clone());
            }
        }
        let shortcuts = plan.quick_access.iter().map(|shortcut| {
            let mut shortcut = shortcut.clone();
            let target = shortcut.target_path.as_deref();
            if let Some(path) = target.and_then(|target| landed.get(target)) {
                shortcut.target_path = Some(path.clone());
            }
            shortcut
        });
        let shortcuts = shortcuts.collect::<Vec<_>>();

        let tx = self
            .operation
            .connection()
            .transaction()
            .map_err(db_error)?;
        write::write_folder_metadata_records(&tx, repo_id, &plan.folder_nodes, &now)?;
        write::write_repository_shortcuts(&tx, repo_id, &shortcuts, &now)?;
        write::write_repository_actions(&tx, repo_id, &plan.repository_actions, &now)?;
        write::write_tag_groups(&tx, repo_id, &plan.tag_groups, &now)?;
        write::write_smart_folders(&tx, repo_id, &plan.smart_folders, &now)?;
        let mut alias_groups = 0;
        for one in self.placed {
            let asset = &plan.assets[one.index];
            let Some(asset_id) = one.asset_ids.first() else {
                continue;
            };
            if !one.companions.is_empty() {
                let primary = (one.path.as_str(), asset_id.as_str());
                let eagle_id = &asset.eagle_asset_id;
                write::write_alias_group(&tx, repo_id, eagle_id, primary, &one.companions, &now)?;
                alias_groups += 1;
            }
            if let Some(source) = &asset.source_thumbnail {
                let root = &self.thumbnail_root;
                let kept = write::keep_thumbnail(&tx, &repo, root, source, &one.path, asset_id);
                if let Err(reason) = kept {
                    warnings.push(
                        warning("missingThumbnail")
                            .with_asset_id(&asset.eagle_asset_id)
                            .with_reason(&reason)
                            .into(),
                    );
                }
            }
        }
        tx.commit().map_err(db_error)?;

        let trashed = |one: &&Placed| plan.assets[one.index].is_deleted;
        Ok(EagleLibraryImportSummary {
            imported_files: self.placed.iter().map(|one| 1 + one.companions.len()).sum(),
            imported_directories: flatten_folder_nodes(&plan.folder_nodes).len(),
            imported_trash_entries: self.placed.iter().filter(trashed).count(),
            imported_shortcuts: shortcuts.len(),
            imported_smart_folders: plan.smart_folders.len(),
            imported_repository_actions: plan.repository_actions.len(),
            imported_tag_groups: plan.tag_groups.len(),
            imported_alias_groups: alias_groups,
            imported_hardlink_groups: alias_groups,
        })
    }
}

/// 收好了的，Eagle 那边连同它的文件夹移走。没收成的、对不上的、和库里那份分不清是不是同一个文件的都留着并说明。
fn move_away(
    gather: &Gather<'_>,
    root: &Path,
    plan: &ConversionPlan,
    response: &GatherResponse,
    warnings: &mut Vec<EagleLibraryImportWarning>,
) {
    let trash = load_trash_manifest(root).unwrap_or_else(|error| {
        crate::app_log!(
            "warn",
            "repository.eagle",
            "trashUnreadable",
            "回收站清单读不出来，Eagle 里删掉的那些不移走。",
            serde_json::json!({ "error": error })
        );
        TrashManifest::default()
    });
    // Eagle 里已经删掉的收进来就进了回收站，去那里找；同一个位置进去过几次的，最后一次是这次的。
    let trash = trash.entries.iter();
    let trash = trash.map(|one| (one.original_path.as_str(), &one.trash_path));
    let trash = trash.collect::<HashMap<_, _>>();
    let placed = response.collected.iter().map(|one| (one.index, &one.path));
    let known = response.duplicates.iter().map(|one| (one.index, &one.path));
    let originals = placed.chain(known).map(|(index, path)| {
        let asset = &plan.assets[index];
        let thrown = trash.get(path.as_str()).filter(|_| asset.is_deleted);
        let original = Original {
            entry: &asset.source_info_dir,
            file: &asset.source_file,
            stamp: None,
            kept: thrown.map_or_else(
                || root.join(path),
                |thrown| repository_trash_dir(root).join(thrown),
            ),
            rule_id: None,
        };
        (asset.eagle_asset_id.as_str(), original)
    });
    let (ids, originals): (Vec<_>, Vec<_>) = originals.unzip();
    let outcomes = take_away(gather.state, &originals, gather.cancellation);
    let mut stopped = false;
    for (id, outcome) in ids.into_iter().zip(outcomes) {
        let Err(mut reason) = outcome else { continue };
        if gather.cancellation.checkpoint() == Err(reason.clone()) {
            // 停下以后没轮到的只说一次。
            if std::mem::replace(&mut stopped, true) {
                continue;
            }
            reason = "停下了，剩下的都没有移走".to_string();
        }
        warnings.push(
            warning("sourceLeft")
                .with_asset_id(id)
                .with_reason(&reason)
                .into(),
        );
    }
}

/// 一件素材在 Eagle 里的信息，标签另外给。
fn metadata_for(asset: &AssetPlan) -> BTreeMap<String, serde_json::Value> {
    let mut metadata_entries = BTreeMap::new();
    metadata_entries.insert(
        "title".to_string(),
        serde_json::Value::String(asset.display_title.clone()),
    );
    metadata_entries.insert(
        "type".to_string(),
        serde_json::Value::String(asset.extension.clone()),
    );
    metadata_entries.insert("favorite".to_string(), serde_json::Value::Bool(false));
    if let Some(note) = asset.note.as_ref() {
        metadata_entries.insert(
            "comment".to_string(),
            serde_json::Value::String(note.clone()),
        );
    }
    if let Some(color) = asset.palette.first() {
        metadata_entries.insert(
            "color".to_string(),
            serde_json::Value::String(color.clone()),
        );
    }
    if !asset.palette.is_empty() {
        metadata_entries.insert(
            "palette".to_string(),
            serde_json::Value::Array(
                asset
                    .palette
                    .iter()
                    .cloned()
                    .map(serde_json::Value::String)
                    .collect(),
            ),
        );
    }
    for (key, value) in &asset.preserved_metadata {
        metadata_entries.insert(key.clone(), value.clone());
    }
    metadata_entries
}

/// Eagle 记下的这几项说的是文件本身，文件内容变了要跟着换；标题、备注、标签和链接是用户的。
const EAGLE_FILE_FACTS: [&str; 5] = ["width", "height", "originalSizeBytes", "color", "palette"];

/// 这些信息里哪些记成 Eagle 填的。没另起名字的，标题就是文件名，和直接入库的一样等插件认出真正的标题。
fn origins_for(asset: &AssetPlan) -> Origins {
    let mut origins = EAGLE_FILE_FACTS
        .iter()
        .map(|key| {
            (
                key.to_string(),
                write::EAGLE_IMPORTER_PLUGIN_SOURCE.to_string(),
            )
        })
        .collect::<Origins>();
    let filename = asset.filename.as_str();
    let stem = filename.rsplit_once('.').map_or(filename, |(stem, _)| stem);
    if [filename, stem].contains(&asset.display_title.as_str()) {
        origins.insert("title".to_string(), FILENAME_ORIGIN.to_string());
    }
    origins
}
