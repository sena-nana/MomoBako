//! 资源库编号：什么样的能用、怎么起，和它在服务目录里对应哪个文件夹。
//!
//! 编号会当文件夹名用，又能从别处来（文件夹里带着的元数据、来源插件、请求），所以收进来以前都过
//! [`check_repository_id`]。拼路径只在 [`repository_state_storage_dir`] 一处，它不信已经登记的编号。

use super::*;

/// 编号最多这么多字节，各系统一个文件夹名都放得下。
const LONGEST_ID: usize = 255;
/// 自己起的编号到这么长就截断，后面接上路径的指纹。
const LONGEST_SLUG: usize = 120;

/// 新来的编号能不能用。只收一段字母、数字、`-`、`_` 和 `.`，字母或数字开头；所以不会有路径分隔符、盘符和 `..`。
pub(in super::super) fn check_repository_id(repo_id: &str) -> Result<(), String> {
    let plain = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.');
    let safe = repo_id.len() <= LONGEST_ID
        && repo_id.bytes().all(plain)
        && repo_id.starts_with(|ch: char| ch.is_ascii_alphanumeric())
        && !repo_id.ends_with('.')
        && !is_reserved_device_name(repo_id);
    if safe {
        return Ok(());
    }
    crate::app_log!(
        "warn",
        "repository.management",
        "repositoryIdRefused",
        "资源库编号不能用，没有登记。",
        serde_json::json!({ "repoId": safe_prefix(repo_id, 80) })
    );
    Err(format!(
        "资源库编号「{}」不能用：只能是字母、数字、-、_ 和 .，以字母或数字开头，最多 {LONGEST_ID} 个",
        safe_prefix(repo_id, 80)
    ))
}

/// 比较编号用的写法，不分大小写。
pub(in super::super) fn repository_id_key(repo_id: &str) -> String {
    repo_id.to_lowercase()
}

/// 没有指定编号时起一个。名字和路径里留不下字母数字，或者太长的，用路径的指纹补。
pub(in super::super) fn new_repository_id(name: &str, path: &str) -> String {
    let slug = slugify_repo_id(name, path);
    if slug.len() <= LONGEST_SLUG && check_repository_id(&slug).is_ok() {
        return slug;
    }
    fingerprinted_repository_id(name, path)
}

/// 带着路径指纹的编号，不同的位置不会一样。
pub(in super::super) fn fingerprinted_repository_id(name: &str, path: &str) -> String {
    let slug = slugify_repo_id(name, path);
    let mark = sha256_hex(&[name.as_bytes(), path.as_bytes()]);
    let kept = safe_prefix(&slug, LONGEST_SLUG).trim_matches('-');
    format!("repo-{kept}-{}", safe_prefix(&mark, 16)).replace("--", "-")
}

pub(in super::super) fn repository_state_storage_root(service_root: &Path) -> PathBuf {
    service_root.join("repositories")
}

/// 这个资源库在服务目录里的文件夹，一定是 `repositories/` 下面的一层，而且不是链接。
///
/// 以前没有核对过编号，登记表里可能有不合规的。还是单独一段名字的照旧用；会指到别处的换成编号的指纹，这样的库照样
/// 打得开、删得掉，它以前指着的地方不碰。下划线开头的名字新编号起不出来，不会撞上。
pub(in super::super) fn repository_state_storage_dir(
    service_root: &Path,
    repo_id: &str,
) -> Result<PathBuf, String> {
    let root = repository_state_storage_root(service_root);
    let one_name = !repo_id.is_empty()
        && repo_id.trim() == repo_id
        && !repo_id.starts_with('.')
        && !is_too_long(repo_id)
        && entry_name_problem(repo_id).is_none();
    let folder = match one_name {
        true => root.join(repo_id),
        false => root.join(format!("_{}", sha256_hex(&[repo_id.as_bytes()]))),
    };
    check_state_storage_dir(&root, &folder)?;
    Ok(folder)
}

/// 核对真实的位置：在就必须是 `root` 里的一层，是链接的不认。
fn check_state_storage_dir(root: &Path, folder: &Path) -> Result<(), String> {
    let refuse = |reason: &str| {
        crate::app_log!(
            "error",
            "repository.storage",
            "stateFolderRefused",
            "资源库在服务目录里的文件夹不对，没有使用。",
            serde_json::json!({ "path": folder.to_string_lossy(), "reason": reason })
        );
        Err(format!(
            "资源库的状态文件夹{reason}，没有使用：{}",
            folder.display()
        ))
    };
    let info = match fs::symlink_metadata(folder) {
        Ok(info) => info,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return refuse(&format!("看不了（{error}）")),
    };
    if !info.is_dir() || info.file_type().is_symlink() {
        return refuse("不是文件夹，或者是链接");
    }
    let inside = root
        .canonicalize()
        .and_then(|root| Ok(folder.canonicalize()?.parent() == Some(root.as_path())));
    match inside {
        Ok(true) => Ok(()),
        Ok(false) => refuse("不在服务目录里"),
        Err(error) => refuse(&format!("看不了（{error}）")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_plain_name_is_an_id() {
        for id in [
            "a",
            "Repo_1.2-b",
            "netease-cloud-music-42",
            "d",
            &"a".repeat(255),
        ] {
            assert_eq!(check_repository_id(id), Ok(()), "{id}");
        }
        for id in [
            "",
            " ",
            ".",
            "..",
            "../a",
            "a/b",
            "a\\b",
            "/a",
            "C:",
            "C:a",
            "c:\\a",
            "a.",
            "a ",
            " a",
            "con",
            "NUL.txt",
            "com1",
            ".momo",
            "_a",
            "-a",
            "a\0",
            "a\n",
            "音乐",
            "a:b",
            &"a".repeat(256),
        ] {
            assert!(check_repository_id(id).is_err(), "{id:?}");
        }
    }

    #[test]
    fn a_made_up_id_is_always_usable() {
        let long = "/very/long".repeat(100);
        for (name, path) in [
            ("Music", "/data/music"),
            ("音乐", "/音乐"),
            ("con", ""),
            ("Deep", long.as_str()),
            ("", ""),
        ] {
            let id = new_repository_id(name, path);
            assert_eq!(check_repository_id(&id), Ok(()), "{id}");
        }
        assert_eq!(
            new_repository_id("Music", "/data/music"),
            "music--data-music"
        );
        assert_ne!(
            new_repository_id("音乐", "/音乐"),
            new_repository_id("图片", "/图片")
        );
    }

    #[test]
    fn a_state_folder_is_always_one_level_inside() {
        let service = test_support::unique_temp_dir("state-folder");
        let root = repository_state_storage_root(&service);
        fs::create_dir_all(&root).unwrap();
        for id in [
            "",
            "..",
            ".",
            "../..",
            "a/../../b",
            "/etc",
            "C:\\x",
            "a\\b",
            "con",
            "a.",
            " a",
            "音乐",
            "music",
        ] {
            let folder = repository_state_storage_dir(&service, id).unwrap();
            assert_eq!(folder.parent(), Some(root.as_path()), "{id:?}");
            let name = folder.file_name().unwrap().to_str().unwrap();
            assert_eq!(entry_name_problem(name), None, "{id:?}");
        }
        assert!(root.join("音乐") == repository_state_storage_dir(&service, "音乐").unwrap());
        fs::write(root.join("file"), "x").unwrap();
        assert!(repository_state_storage_dir(&service, "file").is_err());
        #[cfg(unix)]
        {
            let away = service.join("away");
            fs::create_dir_all(&away).unwrap();
            std::os::unix::fs::symlink(&away, root.join("link")).unwrap();
            assert!(repository_state_storage_dir(&service, "link").is_err());
        }
        fs::remove_dir_all(service).unwrap();
    }
}
