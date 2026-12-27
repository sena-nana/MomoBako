//! 库内复制、硬链接和条目名字的共用做法。

use super::*;

pub(super) fn copy_directory_recursive_with_mode(
    source: &Path,
    source_relative_path: Option<&str>,
    target: &Path,
    target_relative_path: &str,
    hardlink_preferred: bool,
    cancellation: &dyn CancellationCheck,
) -> Result<Vec<HardlinkCopyOutcome>, String> {
    cancellation.checkpoint()?;
    fs::create_dir(target).map_err(io_error)?;
    let mut outcomes = Vec::new();
    for entry in fs::read_dir(source).map_err(io_error)? {
        cancellation.checkpoint()?;
        let entry = entry.map_err(io_error)?;
        let name = entry.file_name().to_string_lossy().to_string();
        if is_internal_repository_dir(&name) {
            continue;
        }

        let child_source = entry.path();
        let child_target = target.join(&name);
        let child_source_relative_path =
            source_relative_path.map(|parent| join_relative_path(parent, &name));
        let child_relative_path = join_relative_path(target_relative_path, &name);
        let metadata = entry.metadata().map_err(io_error)?;
        if metadata.is_dir() {
            outcomes.extend(copy_directory_recursive_with_mode(
                &child_source,
                child_source_relative_path.as_deref(),
                &child_target,
                &child_relative_path,
                hardlink_preferred,
                cancellation,
            )?);
        } else if metadata.is_file() {
            outcomes.push(copy_file_with_mode(
                &child_source,
                child_source_relative_path.as_deref(),
                &child_target,
                &child_relative_path,
                hardlink_preferred,
                cancellation,
            )?);
        }
    }

    Ok(outcomes)
}

pub(super) fn copy_file_with_mode(
    source: &Path,
    source_relative_path: Option<&str>,
    target: &Path,
    target_relative_path: &str,
    hardlink_preferred: bool,
    cancellation: &dyn CancellationCheck,
) -> Result<HardlinkCopyOutcome, String> {
    cancellation.checkpoint()?;
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent).map_err(io_error)?;
    }
    cancellation.checkpoint()?;
    if hardlink_preferred && fs::hard_link(source, target).is_ok() {
        return Ok(HardlinkCopyOutcome {
            source_path: source_relative_path.map(str::to_string),
            target_path: target_relative_path.to_string(),
            link_state: "linked".to_string(),
        });
    }
    copy_file_atomically(source, target, cancellation)?;
    Ok(HardlinkCopyOutcome {
        source_path: source_relative_path.map(str::to_string),
        target_path: target_relative_path.to_string(),
        link_state: "copiedFallback".to_string(),
    })
}

/// 分块复制到同目录临时文件，完整落盘后再原子发布。
fn copy_file_atomically(
    source: &Path,
    target: &Path,
    cancellation: &dyn CancellationCheck,
) -> Result<(), String> {
    let mut input = File::open(source).map_err(io_error)?;
    publish_reader_atomically(&mut input, target, cancellation, |temporary| {
        fs::set_permissions(
            temporary,
            fs::metadata(source).map_err(io_error)?.permissions(),
        )
        .map_err(io_error)
    })
}

#[cfg(test)]
mod cancellation_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct CancelAfter {
        checkpoints: AtomicUsize,
        limit: usize,
    }

    impl CancellationCheck for CancelAfter {
        fn is_cancelled(&self) -> bool {
            self.checkpoints.fetch_add(1, Ordering::AcqRel) + 1 >= self.limit
        }
    }

    #[test]
    fn cancelled_file_copy_removes_temporary_file_and_can_be_retried() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock should be valid")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "momobako-cancel-copy-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(&root).expect("test directory should be created");
        let source = root.join("source.bin");
        let target = root.join("target.bin");
        fs::write(&source, vec![7_u8; 2 * 1024 * 1024]).expect("test source should be written");

        let error = copy_file_with_mode(
            &source,
            None,
            &target,
            "target.bin",
            false,
            &CancelAfter {
                checkpoints: AtomicUsize::new(0),
                limit: 4,
            },
        )
        .expect_err("copy should be cancelled between chunks");
        assert_eq!(error, "repository operation cancelled");
        assert!(!target.exists());
        assert!(fs::read_dir(&root)
            .expect("test directory should remain readable")
            .all(|entry| !entry
                .expect("directory entry should be readable")
                .file_name()
                .to_string_lossy()
                .contains(".momobako-part-")));

        copy_file_with_mode(&source, None, &target, "target.bin", false, &NeverCancelled)
            .expect("retry should publish the complete target");
        assert_eq!(
            fs::metadata(&target).expect("target should exist").len(),
            2 * 1024 * 1024
        );
        let _ = fs::remove_dir_all(root);
    }
}

pub(super) fn replace_file_with_hardlink(
    repo_root: &Path,
    source: &Path,
    target: &Path,
) -> Result<(), String> {
    if !source.is_file() {
        return Err("hardlink source is not a file".to_string());
    }
    if !target.is_file() {
        return Err("hardlink target is not a file".to_string());
    }
    let staging_dir = repository_meta_dir(repo_root).join("hardlink-staging");
    fs::create_dir_all(&staging_dir).map_err(io_error)?;
    let backup = staging_dir.join(format!(
        "{}.bak",
        sha256_hex(&[
            target.to_string_lossy().as_bytes(),
            now_rfc3339().as_bytes()
        ])
    ));
    fs::rename(target, &backup).map_err(io_error)?;
    match fs::hard_link(source, target) {
        Ok(()) => {
            fs::remove_file(&backup).map_err(io_error)?;
            Ok(())
        }
        Err(error) => {
            let restore_result = fs::rename(&backup, target);
            if let Err(restore_error) = restore_result {
                return Err(format!(
                    "hardlink failed: {error}; restore failed: {restore_error}"
                ));
            }
            Err(format!("hardlink failed: {error}"))
        }
    }
}

pub(super) fn validate_new_entry_name(name: &str) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("name cannot be empty".to_string());
    }
    if trimmed.contains(['/', '\\']) {
        return Err("name cannot contain path separators".to_string());
    }
    if trimmed == "." || trimmed == ".." {
        return Err("invalid entry name".to_string());
    }
    if is_internal_repository_dir(trimmed) {
        return Err("internal repository directory is reserved".to_string());
    }
    Ok(trimmed.to_string())
}

/// 新建和改名时用户起的名字。不收的名字起了就从库里消失，在这里就说清楚；复制、移动和还原照样放行。
pub(super) fn validate_listed_entry_name(name: &str) -> Result<String, String> {
    let name = validate_new_entry_name(name)?;
    if is_unlisted_name(&name) {
        return Err(format!("「{name}」不收进资源库，请换个名字。"));
    }
    Ok(name)
}

pub(super) fn parent_relative_path(path: &str) -> String {
    Path::new(path)
        .parent()
        .map(|parent| parent.to_string_lossy().replace('\\', "/"))
        .filter(|value| value != ".")
        .unwrap_or_default()
}

pub(super) fn join_relative_path(parent: &str, name: &str) -> String {
    if parent.is_empty() {
        name.to_string()
    } else {
        format!("{parent}/{name}")
    }
}
