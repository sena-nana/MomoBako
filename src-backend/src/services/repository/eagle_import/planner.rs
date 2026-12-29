//! EagleLibrary 导入计划构建器。
//!
//! 该模块负责把 EagleLibrary 的 JSON 与素材目录解析为仓库导入计划，让宿主与原生插件共用同一套映射规则。

use super::super::gather::{sanitize_filename, sanitize_segment};
use super::super::*;
use super::fields::*;
use super::plan::*;
use super::repository_objects::{
    build_quick_access_plans, build_repository_action_plans, build_tag_group_plans,
};
use super::smart_folder::build_smart_folder_plans;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn build_conversion_plan(
    library_root: &Path,
    repo_id: &str,
    parent_path: &str,
) -> Result<ConversionPlan, String> {
    let library_metadata = load_json_value(&library_root.join("metadata.json"))?;
    let tags_json = load_json_value_or(
        &library_root.join("tags.json"),
        serde_json::json!({
            "historyTags": [],
            "starredTags": [],
        }),
    )?;
    let actions_json =
        load_json_value_or(&library_root.join("actions.json"), Value::Array(Vec::new()))?;
    let saved_filters_json = load_json_value_or(
        &library_root.join("saved-filters.json"),
        Value::Array(Vec::new()),
    )?;
    let mtime_json = load_json_value_or(&library_root.join("mtime.json"), serde_json::json!({}))?;

    let mut folder_index = BTreeMap::new();
    let mut warnings = Vec::new();
    let folder_nodes = build_folder_index(
        library_metadata.get("folders").and_then(Value::as_array),
        parent_path,
        &mut folder_index,
    )?;

    let mut assets = Vec::new();
    let mut output_name_usage = BTreeMap::<String, BTreeSet<String>>::new();
    let images_root = library_root.join("images");
    let mut info_dirs = fs::read_dir(&images_root)
        .map_err(io_error)?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .filter(|path| {
            path.file_name()
                .and_then(|value| value.to_str())
                .is_some_and(|value| value.ends_with(".info"))
        })
        .collect::<Vec<_>>();
    info_dirs.sort_by(|left, right| left.to_string_lossy().cmp(&right.to_string_lossy()));

    for info_dir in info_dirs {
        let metadata_path = info_dir.join("metadata.json");
        if !metadata_path.is_file() {
            continue;
        }
        let metadata = load_json_value(&metadata_path)?;
        if !metadata.is_object() {
            continue;
        }
        assets.push(build_asset_plan(
            &info_dir,
            &metadata,
            &mtime_json,
            &folder_index,
            parent_path,
            &mut output_name_usage,
            &mut warnings,
        )?);
    }

    let smart_folders = build_smart_folder_plans(
        repo_id,
        library_metadata.get("smartFolders"),
        Some(&saved_filters_json),
        &folder_index,
        parent_path,
        &mut warnings,
    )
    .plans;
    let quick_access = build_quick_access_plans(
        repo_id,
        library_metadata.get("quickAccess"),
        &folder_index,
        &smart_folders,
        &assets,
        parent_path,
        &mut warnings,
    );
    let repository_actions =
        build_repository_action_plans(repo_id, Some(&actions_json), &mut warnings);
    let tag_groups = build_tag_group_plans(
        repo_id,
        library_metadata.get("tagsGroups"),
        Some(&tags_json),
        &mut warnings,
    );

    Ok(ConversionPlan {
        assets,
        folder_nodes,
        quick_access,
        repository_actions,
        tag_groups,
        smart_folders,
        warnings,
    })
}

/// Eagle 库里没能读进来的智能文件夹原文：`metadata.json` 的 `smartFolders` 和 `saved-filters.json` 各一份。
/// 写回时要把它们留在原处，不能因为 MomoBako 认不出就从用户的库里删掉。
pub fn unread_eagle_smart_folders(library_root: &Path) -> Result<[Vec<Value>; 2], String> {
    let metadata = load_json_value(&library_root.join("metadata.json"))?;
    let saved_filters = load_json_value_or(
        &library_root.join("saved-filters.json"),
        Value::Array(vec![]),
    )?;
    let mut folder_index = BTreeMap::new();
    build_folder_index(
        metadata.get("folders").and_then(Value::as_array),
        "",
        &mut folder_index,
    )?;
    let found = build_smart_folder_plans(
        "",
        metadata.get("smartFolders"),
        Some(&saved_filters),
        &folder_index,
        "",
        &mut Vec::new(),
    );
    Ok(found.unread)
}

fn load_json_value(path: &Path) -> Result<Value, String> {
    let raw = fs::read_to_string(path).map_err(io_error)?;
    serde_json::from_str(&raw).map_err(json_error)
}

fn load_json_value_or(path: &Path, default: Value) -> Result<Value, String> {
    if path.exists() {
        load_json_value(path)
    } else {
        Ok(default)
    }
}

fn build_folder_index(
    folders: Option<&Vec<Value>>,
    parent_path: &str,
    folder_index: &mut BTreeMap<String, String>,
) -> Result<Vec<FolderNode>, String> {
    let Some(folders) = folders else {
        return Ok(Vec::new());
    };
    let mut nodes = Vec::new();
    let mut sibling_paths = BTreeSet::new();
    for folder in folders {
        let Some(folder) = folder.as_object() else {
            continue;
        };
        let folder_id = folder
            .get("id")
            .and_then(normalize_non_empty_string)
            .ok_or_else(|| "发现缺少 id 的 Eagle 文件夹。".to_string())?;
        let folder_name = folder
            .get("name")
            .and_then(normalize_non_empty_string)
            .unwrap_or_else(|| format!("folder-{}", safe_prefix(&folder_id, 8)));
        let safe_name = sanitize_segment(
            &folder_name,
            &format!("folder-{}", safe_prefix(&folder_id, 8)),
        );
        let unique_name = ensure_unique_segment(&safe_name, &mut sibling_paths, &folder_id);
        let path = join_relative_path(parent_path, &unique_name);
        folder_index.insert(folder_id.clone(), path.clone());
        let password_tip = first_non_empty_string(
            folder,
            &[
                "passwordTips",
                "passwordTip",
                "password_hint",
                "passwordHint",
            ],
        );
        let protected = folder
            .get("password")
            .and_then(normalize_non_empty_string)
            .is_some()
            || password_tip.is_some();
        let children = build_folder_index(
            folder.get("children").and_then(Value::as_array),
            &path,
            folder_index,
        )?;
        nodes.push(FolderNode {
            id: folder_id,
            name: folder_name,
            note: first_non_empty_string(folder, &["description"]),
            icon: first_non_empty_string(folder, &["icon"]),
            color: first_non_empty_string(folder, &["iconColor"]),
            path,
            protected,
            password_tip,
            children,
        });
    }
    Ok(nodes)
}

fn build_asset_plan(
    info_dir: &Path,
    asset_metadata: &Value,
    mtime_json: &Value,
    folder_index: &BTreeMap<String, String>,
    parent_path: &str,
    output_name_usage: &mut BTreeMap<String, BTreeSet<String>>,
    warnings: &mut Vec<EagleLibraryImportWarning>,
) -> Result<AssetPlan, String> {
    let asset = asset_metadata
        .as_object()
        .ok_or_else(|| format!("invalid asset metadata: {}", info_dir.to_string_lossy()))?;
    let eagle_asset_id = asset
        .get("id")
        .and_then(normalize_non_empty_string)
        .ok_or_else(|| format!("{} 缺少素材 id。", info_dir.to_string_lossy()))?;
    let source_file = select_source_file(info_dir, asset)?;
    let source_thumbnail = select_thumbnail_file(info_dir)?;
    let extension = source_file
        .extension()
        .and_then(|value| value.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    let folder_ids = dedupe_preserve_order(
        asset
            .get("folders")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(normalize_non_empty_string)
            .collect(),
    );
    let mut target_dirs = Vec::<(String, String)>::new();
    if folder_ids.is_empty() {
        target_dirs.push((String::new(), parent_path.to_string()));
    } else {
        for folder_id in &folder_ids {
            if let Some(target_dir) = folder_index.get(folder_id) {
                target_dirs.push((folder_id.clone(), target_dir.clone()));
            } else {
                warnings.push(
                    warning("missingFolder")
                        .with_asset_id(&eagle_asset_id)
                        .with_folder_id(folder_id)
                        .into(),
                );
            }
        }
        if target_dirs.is_empty() {
            target_dirs.push((String::new(), parent_path.to_string()));
        }
    }

    let fallback_name = format!(
        "asset-{}.{}",
        safe_prefix(&eagle_asset_id, 8),
        if extension.is_empty() {
            "bin"
        } else {
            &extension
        }
    );
    let filename = sanitize_filename(
        &source_file
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or("asset.bin"),
        &fallback_name,
    );
    let mut memberships = Vec::new();
    for (index, (folder_id, target_dir)) in target_dirs.iter().enumerate() {
        let directory_usage = output_name_usage.entry(target_dir.clone()).or_default();
        let member_filename = ensure_unique_filename(
            &filename,
            directory_usage,
            &format!(
                "{}-{}",
                eagle_asset_id,
                if folder_id.is_empty() {
                    index.to_string()
                } else {
                    folder_id.clone()
                }
            ),
        );
        memberships.push(AssetMembership {
            folder_id: folder_id.clone(),
            target_relative_path: join_relative_path(target_dir, &member_filename),
            target_relative_dir: target_dir.clone(),
            target_filename: member_filename,
            role: if index == 0 { "primary" } else { "alias" }.to_string(),
        });
    }
    if source_thumbnail.is_none() {
        warnings.push(
            warning("missingThumbnail")
                .with_asset_id(&eagle_asset_id)
                .with_details(serde_json::json!({ "sourceInfoDir": info_dir.to_string_lossy() }))
                .into(),
        );
    }
    let fallback_title = source_file
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or("asset")
        .to_string();
    let name = asset.get("name").and_then(normalize_non_empty_string);
    Ok(AssetPlan {
        eagle_asset_id: eagle_asset_id.clone(),
        source_info_dir: info_dir.to_path_buf(),
        source_file,
        filename,
        source_thumbnail,
        memberships,
        named: name.is_some(),
        display_title: name.unwrap_or(fallback_title),
        extension,
        tags: dedupe_preserve_order(
            asset
                .get("tags")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(normalize_non_empty_string)
                .collect(),
        ),
        note: asset.get("annotation").and_then(normalize_non_empty_string),
        palette: normalize_eagle_palette(asset.get("palettes")),
        is_deleted: asset
            .get("isDeleted")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        preserved_metadata: build_preserved_metadata(
            &eagle_asset_id,
            info_dir,
            asset,
            mtime_json,
            warnings,
        ),
    })
}

fn select_source_file(
    info_dir: &Path,
    asset_metadata: &serde_json::Map<String, Value>,
) -> Result<PathBuf, String> {
    let logical_name = first_non_empty_string(asset_metadata, &["name"]).unwrap_or_default();
    let logical_ext = first_non_empty_string(asset_metadata, &["ext"]).unwrap_or_default();
    let expected_name = if logical_name.is_empty() || logical_ext.is_empty() {
        String::new()
    } else {
        format!("{logical_name}.{logical_ext}")
    };
    let candidates = fs::read_dir(info_dir)
        .map_err(io_error)?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .filter(|path| path.file_name().and_then(|value| value.to_str()) != Some("metadata.json"))
        .filter(|path| !is_thumbnail_candidate(path))
        .collect::<Vec<_>>();
    if candidates.is_empty() {
        return Err(format!(
            "{} 未找到可转换的原始文件。",
            info_dir.to_string_lossy()
        ));
    }
    let exact_matches = candidates
        .iter()
        .filter(|path| {
            path.file_name().and_then(|value| value.to_str()) == Some(expected_name.as_str())
        })
        .cloned()
        .collect::<Vec<_>>();
    if exact_matches.len() == 1 {
        return Ok(exact_matches[0].clone());
    }
    if candidates.len() == 1 {
        return Ok(candidates[0].clone());
    }
    let mut sized = candidates
        .into_iter()
        .map(|path| {
            let size = fs::metadata(&path).map_err(io_error)?.len();
            Ok((path, size))
        })
        .collect::<Result<Vec<_>, String>>()?;
    sized.sort_by(|left, right| right.1.cmp(&left.1));
    if sized.len() >= 2 && sized[0].1 > sized[1].1 {
        return Ok(sized[0].0.clone());
    }
    Err(format!("{} 原始文件存在歧义。", info_dir.to_string_lossy()))
}

fn select_thumbnail_file(info_dir: &Path) -> Result<Option<PathBuf>, String> {
    let mut thumbnails = fs::read_dir(info_dir)
        .map_err(io_error)?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.is_file() && is_thumbnail_candidate(path))
        .collect::<Vec<_>>();
    if thumbnails.is_empty() {
        return Ok(None);
    }
    thumbnails.sort_by(|left, right| left.to_string_lossy().cmp(&right.to_string_lossy()));
    Ok(thumbnails.into_iter().next())
}

fn is_thumbnail_candidate(path: &Path) -> bool {
    path.file_stem()
        .and_then(|value| value.to_str())
        .is_some_and(|value| value.ends_with("_thumbnail"))
}

pub(super) fn prefix_relative_path(parent_path: &str, path: &str) -> String {
    if parent_path.is_empty() {
        path.to_string()
    } else if path.is_empty() {
        parent_path.to_string()
    } else {
        format!("{parent_path}/{path}")
    }
}

fn ensure_unique_segment(
    candidate: &str,
    siblings: &mut BTreeSet<String>,
    stable_key: &str,
) -> String {
    if siblings.insert(candidate.to_string()) {
        return candidate.to_string();
    }
    let unique = format!("{candidate} ({})", safe_prefix(stable_key, 8));
    siblings.insert(unique.clone());
    unique
}

fn ensure_unique_filename(
    candidate: &str,
    siblings: &mut BTreeSet<String>,
    stable_key: &str,
) -> String {
    if siblings.insert(candidate.to_string()) {
        return candidate.to_string();
    }
    let path = Path::new(candidate);
    let stem = path
        .file_stem()
        .and_then(|value| value.to_str())
        .unwrap_or(candidate);
    let suffix = path
        .extension()
        .and_then(|value| value.to_str())
        .map(|value| format!(".{value}"))
        .unwrap_or_default();
    let unique = format!("{stem} [{}]{suffix}", safe_prefix(stable_key, 8));
    siblings.insert(unique.clone());
    unique
}

pub(super) fn unique_id(seed: &str, used_ids: &mut BTreeSet<String>) -> String {
    let base = slugify_ascii_component(seed);
    if used_ids.insert(base.clone()) {
        return base;
    }
    let mut index = 2;
    loop {
        let candidate = format!("{base}-{index}");
        if used_ids.insert(candidate.clone()) {
            return candidate;
        }
        index += 1;
    }
}
