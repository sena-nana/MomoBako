//! 库内复制、硬链接和条目名字的共用做法。

use super::*;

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
    fn cancelled_publish_removes_temporary_file_and_can_be_retried() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock should be valid")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "momobako-cancel-copy-{}-{nonce}",
            std::process::id()
        ));
        fs::create_dir_all(&root).expect("test directory should be created");
        let target = root.join("target.bin");
        let bytes = vec![7_u8; 2 * 1024 * 1024];
        let publish = |stop: &dyn CancellationCheck| {
            publish_reader_atomically(&mut bytes.as_slice(), &target, stop, |_| Ok(()))
        };

        let error = publish(&CancelAfter {
            checkpoints: AtomicUsize::new(0),
            limit: 3,
        })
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

        publish(&NeverCancelled).expect("retry should publish the complete target");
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
