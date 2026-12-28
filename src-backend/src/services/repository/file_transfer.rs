//! 资源库能不能在本机读写，和在库里移动时的核对。

use super::*;

pub(crate) const LOCAL_ROOT_PATH_CAPABILITY: &str = "localRootPath";

pub(crate) fn backend_has_capability(backend: &RepositoryBackendSummary, capability: &str) -> bool {
    backend.capabilities.iter().any(|value| value == capability)
}

pub(crate) fn backend_summary_supports_local_root_access(
    backend: &RepositoryBackendSummary,
) -> bool {
    backend.kind == "filesystem" && backend_has_capability(backend, LOCAL_ROOT_PATH_CAPABILITY)
}

pub(crate) fn backend_summary_supports_local_read_access(
    backend: &RepositoryBackendSummary,
) -> bool {
    backend_summary_supports_local_root_access(backend) && backend_has_capability(backend, "read")
}

pub(crate) fn backend_summary_supports_local_write_access(
    backend: &RepositoryBackendSummary,
) -> bool {
    backend_summary_supports_local_root_access(backend) && backend_has_capability(backend, "write")
}

pub(super) fn repository_supports_local_root_access(repo: &RepositoryRecord) -> bool {
    backend_summary_supports_local_root_access(&repo.summary.backend)
}

pub(super) fn repository_supports_local_read_access(repo: &RepositoryRecord) -> bool {
    backend_summary_supports_local_read_access(&repo.summary.backend)
}

pub(super) fn repository_supports_local_write_access(repo: &RepositoryRecord) -> bool {
    backend_summary_supports_local_write_access(&repo.summary.backend)
}

pub(super) fn ensure_repository_supports_local_write_access(
    repo: &RepositoryRecord,
    action: &str,
) -> Result<(), String> {
    if repository_supports_local_write_access(repo) {
        Ok(())
    } else {
        Err(format!(
            "{action} is only supported for repositories with local write access"
        ))
    }
}

#[derive(Debug, Clone)]
pub(super) struct FileMovePlanEntry {
    pub(super) source_relative_path: String,
    pub(super) target_relative_path: String,
    pub(super) is_directory: bool,
}

/// 同一批里已经定下的目标名字。名字按这个系统的规则比，只差大小写的在 Windows 和 macOS 上算重名。
#[derive(Default)]
pub(super) struct PlannedNames(HashSet<String>);

impl PlannedNames {
    /// 占下一个名字，已经有了返回 `false`。
    pub(super) fn claim(&mut self, name: &str) -> bool {
        self.0.insert(entry_name_key(name, NAMES_FOLD))
    }

    fn has(&self, name: &str) -> bool {
        self.0.contains(&entry_name_key(name, NAMES_FOLD))
    }
}

pub(super) fn validate_repository_move_entries(
    source_paths: &[String],
    repo_root: &Path,
    target_dir: &Path,
) -> Result<Vec<FileMovePlanEntry>, String> {
    let target_canonical_parent = target_dir.canonicalize().map_err(io_error)?;
    let mut planned_names = PlannedNames::default();
    let mut plan = Vec::with_capacity(source_paths.len());

    for source_path in source_paths {
        let source_relative = normalize_entry_path(source_path)?;
        let source = resolve_repository_relative_path(repo_root, &source_relative)?;
        if !source.exists() {
            return Err(format!("source path does not exist: {source_relative}"));
        }

        let source_canonical = source.canonicalize().map_err(io_error)?;
        let source_parent = source_canonical
            .parent()
            .ok_or_else(|| format!("invalid source path: {source_relative}"))?;
        if source_parent == target_canonical_parent {
            return Err("不能移动到原目录".to_string());
        }

        let name = source
            .file_name()
            .map(|value| value.to_string_lossy().to_string())
            .ok_or_else(|| format!("invalid source path: {source_relative}"))?;
        let target_name = validate_new_entry_name(&name)?;
        let target = target_dir.join(&target_name);
        let target_relative_path = target
            .strip_prefix(repo_root)
            .map_err(path_error)?
            .to_string_lossy()
            .replace('\\', "/");
        if target.exists() || planned_names.has(&name) {
            return Err(format!("entry already exists: {target_name}"));
        }

        let is_directory = source.is_dir();
        if is_directory && target_canonical_parent.starts_with(&source_canonical) {
            return Err("文件夹不能移动到自身或其子文件夹内".to_string());
        }
        if !is_directory && !source.is_file() {
            return Err(format!("unsupported source path type: {source_relative}"));
        }

        planned_names.claim(&target_name);
        plan.push(FileMovePlanEntry {
            source_relative_path: source_relative,
            target_relative_path,
            is_directory,
        });
    }

    Ok(plan)
}
