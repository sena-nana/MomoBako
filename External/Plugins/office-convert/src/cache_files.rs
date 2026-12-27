//! 资源库里的预览缓存：核对目录和文件是真的，写 PDF 时先写旁边再改名。
//!
//! 资源库可能来自别人（共享盘、解压的包），`.momo/cache` 下面可能被放了指向库外的链接。目录逐级核对不是链接，
//! PDF 只认普通文件；清理时遇到链接只删链接本身。

use super::*;

/// 预览缓存目录：库根以下每一级都必须是真的目录，不是链接。`create` 为真时缺的建出来；为假时缺了返回空。
pub(super) fn checked_cache_dir(repo_root: &Path, create: bool) -> Result<Option<PathBuf>, String> {
    let wanted = repository_cache_dir(repo_root);
    let below = wanted
        .strip_prefix(repo_root)
        .map_err(|error| error.to_string())?;
    let mut dir = repo_root.to_path_buf();
    for part in below {
        dir.push(part);
        if create {
            match fs::create_dir(&dir) {
                Err(error) if error.kind() != std::io::ErrorKind::AlreadyExists => {
                    return Err(format!("预览缓存目录建不了：{}：{error}", dir.display()));
                }
                _ => {}
            }
        }
        match fs::symlink_metadata(&dir) {
            Ok(found) if found.is_dir() => {}
            Ok(_) => {
                return Err(format!(
                    "预览缓存目录不是真的目录，没有使用：{}",
                    dir.display()
                ));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && !create => {
                return Ok(None);
            }
            Err(error) => {
                return Err(format!("预览缓存目录查不了：{}：{error}", dir.display()));
            }
        }
    }
    Ok(Some(dir))
}

/// 已经有的 PDF 能不能直接用。只认普通文件；是链接时当作没有，重新转换会把链接换掉。
pub(super) fn is_cached_pdf(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|found| found.is_file())
}

/// 把转换结果放到 `pdf_path`：先写成旁边的新文件，写完再改名。中途失败不会留下半份 PDF；原来是链接时换掉的是
/// 链接，不会写到它指的地方。
pub(super) fn place_pdf(generated: &Path, pdf_path: &Path) -> Result<(), String> {
    let name = pdf_path.file_name().ok_or("PDF 没有文件名")?;
    let beside = pdf_path.with_file_name(format!(
        "{}.{}-{}.part",
        name.to_string_lossy(),
        std::process::id(),
        OffsetDateTime::now_utc().unix_timestamp_nanos()
    ));
    let write = || -> std::io::Result<()> {
        let mut from = fs::File::open(generated)?;
        // `create_new` 不会顺着链接写。
        let mut to = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&beside)?;
        std::io::copy(&mut from, &mut to)?;
        to.sync_all()?;
        drop(to);
        fs::rename(&beside, pdf_path)
    };
    write().map_err(|error| {
        let _ = fs::remove_file(&beside);
        format!("预览 PDF 放不进缓存：{}：{error}", pdf_path.display())
    })
}

/// 清空一个目录，返回删掉的文件数。链接只删自己，不进去。
pub(super) fn remove_files_recursively(
    runtime: &RuntimeContext,
    root: &Path,
) -> Result<i64, String> {
    let mut removed = 0_i64;
    for entry in fs::read_dir(root).map_err(io_error)? {
        let entry = entry.map_err(io_error)?;
        let path = entry.path();
        if entry.file_type().map_err(io_error)?.is_dir() {
            removed += remove_files_recursively(runtime, &path)?;
            if let Err(error) = fs::remove_dir(&path) {
                write_runtime_warning(
                    runtime,
                    "previewCacheCleanupFailed",
                    "Office 预览缓存目录清理失败。",
                    serde_json::json!({
                        "path": path.to_string_lossy().to_string(),
                        "error": error.to_string(),
                    }),
                );
            }
            continue;
        }
        // Windows 上指向目录的链接要按目录删。
        fs::remove_file(&path)
            .or_else(|error| fs::remove_dir(&path).map_err(|_| error))
            .map_err(io_error)?;
        removed += 1;
    }
    Ok(removed)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn workspace(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("office-cache-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for dir in ["repo", "outside"] {
            fs::create_dir_all(root.join(dir)).unwrap();
        }
        fs::write(root.join("outside/secret.pdf"), "secret").unwrap();
        fs::write(root.join("new.pdf"), "new").unwrap();
        root
    }

    #[test]
    fn a_linked_cache_directory_is_refused_at_every_level() {
        let root = workspace("dirs");
        let repo = root.join("repo");
        assert_eq!(checked_cache_dir(&repo, false).unwrap(), None);
        for level in [".momo", ".momo/cache", ".momo/cache/office-preview"] {
            let _ = fs::remove_dir_all(repo.join(".momo"));
            fs::create_dir_all(repo.join(level).parent().unwrap()).unwrap();
            symlink(root.join("outside"), repo.join(level)).unwrap();
            assert!(checked_cache_dir(&repo, true).is_err(), "{level}");
            assert!(checked_cache_dir(&repo, false).is_err(), "{level}");
            fs::remove_file(repo.join(level)).unwrap();
        }
        let dir = checked_cache_dir(&repo, true).unwrap().unwrap();
        assert_eq!(dir, repository_cache_dir(&repo));
        assert_eq!(fs::read_dir(root.join("outside")).unwrap().count(), 1);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_linked_pdf_is_not_read_and_gets_replaced() {
        let root = workspace("file");
        let dir = checked_cache_dir(&root.join("repo"), true)
            .unwrap()
            .unwrap();
        let pdf = dir.join("a.pdf");
        symlink(root.join("outside/secret.pdf"), &pdf).unwrap();
        assert!(!is_cached_pdf(&pdf));
        place_pdf(&root.join("new.pdf"), &pdf).unwrap();
        assert!(is_cached_pdf(&pdf));
        assert_eq!(fs::read_to_string(&pdf).unwrap(), "new");
        assert_eq!(
            fs::read_to_string(root.join("outside/secret.pdf")).unwrap(),
            "secret"
        );
        // 放不进去时旁边不留半份。
        fs::create_dir_all(dir.join("b.pdf/x")).unwrap();
        assert!(place_pdf(&root.join("new.pdf"), &dir.join("b.pdf")).is_err());
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
        fs::remove_dir_all(root).unwrap();
    }
}
