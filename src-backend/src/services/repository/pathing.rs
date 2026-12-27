//! Repository path normalization and trash path resolution.

use super::*;

pub(super) fn normalize_repository_root_for_backend(
    service_root: &Path,
    path: &str,
    backend: &RepositoryBackendRecord,
    must_exist: bool,
) -> Result<PathBuf, String> {
    let repo_root = PathBuf::from(path);
    let plugin_registry = plugin_catalog(service_root);
    let backend_summary = backend_summary_from_registry(&plugin_registry, &backend.plugin_id);
    if !backend_summary_supports_local_root_access(&backend_summary) {
        return Ok(repo_root);
    }

    if must_exist || repo_root.exists() {
        return canonicalize_local_path(&repo_root);
    }

    if let Some(parent) = repo_root.parent() {
        if parent.exists() {
            let parent = canonicalize_local_path(parent)?;
            if let Some(name) = repo_root.file_name() {
                return Ok(parent.join(name));
            }
        }
    }

    if repo_root.is_relative() {
        return Ok(std::env::current_dir().map_err(io_error)?.join(repo_root));
    }

    Ok(repo_root)
}

pub(super) fn canonicalize_local_path(path: &Path) -> Result<PathBuf, String> {
    let canonical = path.canonicalize().map_err(io_error)?;
    Ok(strip_windows_verbatim_prefix(canonical))
}

/// 真实的位置；不在的和来源的网址原样交回。
pub(super) fn real_path(path: &Path) -> PathBuf {
    canonicalize_local_path(path).unwrap_or_else(|_| path.to_path_buf())
}

/// `inner` 是不是就是 `outer` 或者在它里面。不分大小写的系统上按那样比。
pub(super) fn place_holds(outer: &Path, inner: &Path) -> bool {
    let key = |path: &Path| {
        path.components()
            .map(|part| entry_name_key(&part.as_os_str().to_string_lossy(), NAMES_FOLD))
            .collect::<Vec<_>>()
    };
    key(inner).starts_with(&key(outer))
}

/// 两个路径是不是同一个地方，按真实位置比。
pub(super) fn same_place(one: &Path, other: &Path) -> bool {
    let (one, other) = (real_path(one), real_path(other));
    place_holds(&one, &other) && place_holds(&other, &one)
}

#[cfg(target_os = "windows")]
pub(super) fn strip_windows_verbatim_prefix(path: PathBuf) -> PathBuf {
    let value = path.to_string_lossy();
    if let Some(stripped) = value.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{stripped}"));
    }
    if let Some(stripped) = value.strip_prefix(r"\\?\") {
        return PathBuf::from(stripped);
    }
    path
}

#[cfg(not(target_os = "windows"))]
pub(super) fn strip_windows_verbatim_prefix(path: PathBuf) -> PathBuf {
    path
}

pub(super) fn normalize_directory_path(path: &str) -> Result<String, String> {
    normalize_relative_path(path, true)
}

pub(super) fn normalize_entry_path(path: &str) -> Result<String, String> {
    let normalized = normalize_relative_path(path, false)?;
    if normalized.is_empty() {
        return Err("path cannot be empty".to_string());
    }
    Ok(normalized)
}

pub(super) fn normalize_special_location(value: Option<&str>) -> Result<Option<String>, String> {
    match value.map(str::trim).filter(|item| !item.is_empty()) {
        Some("trash") => Ok(Some("trash".to_string())),
        Some(value) => Err(format!("unsupported file browser location: {value}")),
        None => Ok(None),
    }
}

pub(super) fn normalize_relative_path(path: &str, allow_empty: bool) -> Result<String, String> {
    let trimmed = path.trim().replace('\\', "/").trim_matches('/').to_string();
    if trimmed.is_empty() {
        return if allow_empty {
            Ok(String::new())
        } else {
            Err("path cannot be empty".to_string())
        };
    }

    let mut parts = Vec::new();
    for part in trimmed.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            return Err("path cannot escape repository root".to_string());
        }
        if is_internal_repository_dir(part) {
            return Err("internal repository directory is reserved".to_string());
        }
        check_path_part(part)?;
        parts.push(part);
    }

    let normalized = parts.join("/");
    if normalized.is_empty() && allow_empty {
        Ok(String::new())
    } else if normalized.is_empty() {
        Err("path cannot be empty".to_string())
    } else {
        Ok(normalized)
    }
}

pub(super) fn resolve_repository_relative_path(
    repo_root: &Path,
    relative_path: &str,
) -> Result<PathBuf, String> {
    if relative_path.is_empty() {
        return Ok(repo_root.to_path_buf());
    }

    let normalized = normalize_relative_path(relative_path, true)?;
    let mut path = repo_root.to_path_buf();
    for part in normalized.split('/') {
        if !part.is_empty() {
            path.push(part);
        }
    }
    // Windows 给长名字另起的短名（`MOMO~1`）里都有波浪号，只有它们要看真实路径。
    if normalized.contains('~') && reaches_internal_dir(repo_root, &path) {
        return Err("internal repository directory is reserved".to_string());
    }
    Ok(path)
}

/// 解析链接和短名以后，`path` 是不是落在库里宿主自己的文件夹里。还不存在的部分按写的算。
pub(super) fn reaches_internal_dir(repo_root: &Path, path: &Path) -> bool {
    let real = |path: &Path| path.ancestors().find_map(|one| fs::canonicalize(one).ok());
    let Some(target) = real(path) else {
        return false;
    };
    let inside = match real(repo_root) {
        Some(root) => target.strip_prefix(&root).unwrap_or(&target),
        None => &target,
    };
    inside
        .components()
        .any(|part| is_internal_repository_dir(&part.as_os_str().to_string_lossy()))
}

pub(super) fn resolve_trash_relative_path(
    trash_root: &Path,
    relative_path: &str,
) -> Result<PathBuf, String> {
    if relative_path.is_empty() {
        return Ok(trash_root.to_path_buf());
    }

    let normalized = normalize_trash_relative_path(relative_path, true)?;
    let mut path = trash_root.to_path_buf();
    for part in normalized.split('/') {
        if !part.is_empty() {
            path.push(part);
        }
    }
    Ok(path)
}

pub(super) fn normalize_trash_relative_path(
    path: &str,
    allow_empty: bool,
) -> Result<String, String> {
    let trimmed = path.trim().replace('\\', "/").trim_matches('/').to_string();
    if trimmed.is_empty() {
        return if allow_empty {
            Ok(String::new())
        } else {
            Err("path cannot be empty".to_string())
        };
    }

    let mut parts = Vec::new();
    for part in trimmed.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            return Err("path cannot escape trash root".to_string());
        }
        check_path_part(part)?;
        parts.push(part);
    }

    let normalized = parts.join("/");
    if normalized.is_empty() && allow_empty {
        Ok(String::new())
    } else if normalized.is_empty() {
        Err("path cannot be empty".to_string())
    } else {
        Ok(normalized)
    }
}

/// 文件名的字节数上限。
const LONGEST_NAME: usize = 255;

/// 给要进回收站的东西定一个位置。名字后面带一段唯一标识，用过的位置永不再用：操作记录靠位置认东西，
/// 同名文件先后删两次也不能认混。给人看的名字从清单里原来的路径取。
///
/// 上级照原来的摆；上级正好在另一个删掉的文件夹里面时放最外层，免得跟着它一起被放回去。
pub(super) fn unique_trash_target_path(
    trash_root: &Path,
    manifest: &TrashManifest,
    entry_path: &str,
) -> Result<PathBuf, String> {
    let mark = format!("~{}", &operation::unique_suffix(entry_path)[..16]);
    let entry = Path::new(entry_path);
    let name = entry
        .file_name()
        .map(|value| value.to_string_lossy().to_string())
        .ok_or_else(|| format!("invalid entry path: {entry_path}"))?;
    // 最后一个点后面太长、和标识一起放不下的不是真的扩展名，和名字一起截。
    let extension = entry
        .extension()
        .map(|value| format!(".{}", value.to_string_lossy()))
        .filter(|extension| mark.len() + extension.len() < LONGEST_NAME)
        .unwrap_or_default();
    let stem = name.strip_suffix(&extension).unwrap_or(&name);
    let parent = parent_relative_path(entry_path);
    let target_parent = match find_trash_manifest_entry(manifest, &parent) {
        Some(_) => trash_root.to_path_buf(),
        None => resolve_trash_relative_path(trash_root, &parent)?,
    };
    fs::create_dir_all(&target_parent).map_err(io_error)?;
    let ending = format!("{mark}{extension}");
    let mut kept = stem.len().min(LONGEST_NAME - ending.len());
    while !stem.is_char_boundary(kept) {
        kept -= 1;
    }
    Ok(target_parent.join(format!("{}{ending}", &stem[..kept])))
}

pub(super) fn trash_relative_path_for_target(
    trash_root: &Path,
    target_abs: &Path,
) -> Result<String, String> {
    target_abs
        .strip_prefix(trash_root)
        .map_err(path_error)
        .map(|path| path.to_string_lossy().replace('\\', "/"))
}
