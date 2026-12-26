//! Trash manifest persistence and restore safety helpers.

use super::*;

pub(super) fn load_trash_manifest(repo_root: &Path) -> Result<TrashManifest, String> {
    let manifest_path = repository_trash_manifest_path(repo_root);
    if !manifest_path.exists() {
        return Ok(TrashManifest::default());
    }

    let raw = fs::read_to_string(manifest_path).map_err(io_error)?;
    if raw.trim().is_empty() {
        return Ok(TrashManifest::default());
    }
    serde_json::from_str::<TrashManifest>(&raw).map_err(json_error)
}

pub(super) fn save_trash_manifest(
    repo_root: &Path,
    manifest: &TrashManifest,
) -> Result<(), String> {
    let meta_dir = repository_meta_dir(repo_root);
    fs::create_dir_all(&meta_dir).map_err(io_error)?;
    let manifest_json = serde_json::to_string_pretty(manifest).map_err(json_error)?;
    fs::write(repository_trash_manifest_path(repo_root), manifest_json).map_err(io_error)
}

pub(super) fn trash_path_matches_or_descends(path: &str, ancestor: &str) -> bool {
    path == ancestor || path.starts_with(&format!("{ancestor}/"))
}

pub(super) fn relative_suffix(path: &str, ancestor: &str) -> Option<String> {
    if path == ancestor {
        Some(String::new())
    } else {
        path.strip_prefix(&format!("{ancestor}/"))
            .map(ToString::to_string)
    }
}

pub(super) fn find_trash_manifest_entry<'a>(
    manifest: &'a TrashManifest,
    trash_path: &str,
) -> Option<&'a TrashManifestEntry> {
    manifest
        .entries
        .iter()
        .filter(|entry| trash_path_matches_or_descends(trash_path, &entry.trash_path))
        .max_by_key(|entry| entry.trash_path.len())
}

pub(super) fn original_path_for_trash_path(entry: &TrashManifestEntry, trash_path: &str) -> String {
    match relative_suffix(trash_path, &entry.trash_path) {
        Some(suffix) if suffix.is_empty() => entry.original_path.clone(),
        Some(suffix) => join_relative_path(&entry.original_path, &suffix),
        None => entry.original_path.clone(),
    }
}

pub(super) fn remove_manifest_paths(manifest: &mut TrashManifest, trash_path: &str) {
    manifest
        .entries
        .retain(|entry| !trash_path_matches_or_descends(&entry.trash_path, trash_path));
}

pub(super) fn prune_empty_trash_parents(
    trash_root: &Path,
    restored_trash_path: &str,
) -> Result<(), String> {
    let mut current = parent_relative_path(restored_trash_path);
    while !current.is_empty() {
        let dir = resolve_trash_relative_path(trash_root, &current)?;
        if dir.exists() && dir.is_dir() && fs::read_dir(&dir).map_err(io_error)?.next().is_none() {
            fs::remove_dir(&dir).map_err(io_error)?;
            current = parent_relative_path(&current);
        } else {
            break;
        }
    }
    Ok(())
}

/// 东西已经不在回收站里的，清单也去掉。
pub(super) fn drop_missing_manifest_entries(repo_root: &Path) -> Result<(), String> {
    let trash_root = repository_trash_dir(repo_root);
    let mut manifest = load_trash_manifest(repo_root)?;
    let before = manifest.entries.len();
    manifest
        .entries
        .retain(|entry| trash_root.join(&entry.trash_path).exists());
    if manifest.entries.len() == before {
        return Ok(());
    }
    save_trash_manifest(repo_root, &manifest)
}

/// 要放回去的每一项：回收站里的路径和原来的路径。给了 `only` 就只放那一项，它可以是删掉的文件夹里面的。
///
/// 原来的位置已经有同名文件夹时合并进去：把它拆成里面的一项一项。有一个文件的位置被占就整批不动。
pub(super) fn trash_restore_plan(
    repo_root: &Path,
    only: Option<&str>,
) -> Result<Vec<(String, String)>, String> {
    let trash_root = repository_trash_dir(repo_root);
    let manifest = load_trash_manifest(repo_root)?;
    let mut wanted = match only {
        Some(trash_path) => {
            if !resolve_trash_relative_path(&trash_root, trash_path)?.exists() {
                return Err(format!("trash entry not found: {trash_path}"));
            }
            let entry = find_trash_manifest_entry(&manifest, trash_path)
                .ok_or_else(|| format!("trash metadata not found: {trash_path}"))?;
            vec![(
                trash_path.to_string(),
                original_path_for_trash_path(entry, trash_path),
            )]
        }
        None => manifest
            .entries
            .iter()
            .map(|entry| (entry.trash_path.clone(), entry.original_path.clone()))
            .collect(),
    };
    wanted.sort();
    // 整个文件夹要放回去时，里面单独记过的不用再放一遍。
    let mut whole = Vec::<String>::new();
    wanted.retain(|(trash_path, _)| {
        let inside = whole
            .iter()
            .any(|folder| trash_path_matches_or_descends(trash_path, folder));
        if !inside {
            whole.push(trash_path.clone());
        }
        !inside
    });
    let mut plan = Vec::new();
    for (trash_path, original) in wanted {
        plan_restore(repo_root, &trash_root, trash_path, original, &mut plan)?;
    }
    Ok(plan)
}

fn plan_restore(
    repo_root: &Path,
    trash_root: &Path,
    trash_path: String,
    original: String,
    plan: &mut Vec<(String, String)>,
) -> Result<(), String> {
    let source = resolve_trash_relative_path(trash_root, &trash_path)?;
    if !source.exists() {
        return Ok(());
    }
    let target = resolve_repository_relative_path(repo_root, &original)?;
    if !target.exists() {
        plan.push((trash_path, original));
        return Ok(());
    }
    if !(source.is_dir() && target.is_dir()) {
        return Err(format!("target already exists: {original}"));
    }
    for entry in fs::read_dir(&source).map_err(io_error)? {
        let name = entry
            .map_err(io_error)?
            .file_name()
            .to_string_lossy()
            .to_string();
        plan_restore(
            repo_root,
            trash_root,
            join_relative_path(&trash_path, &name),
            join_relative_path(&original, &name),
            plan,
        )?;
    }
    Ok(())
}
