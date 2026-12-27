//! 资源库编号：什么样的能用、怎么起，和它在服务目录里对应哪个文件夹。
//!
//! 编号会当文件夹名用，又能从别处来（文件夹里带着的元数据、来源插件、请求），所以收进来以前都过
//! [`check_repository_id`]；文件夹里带着的可能是以前的版本起的，放宽到 [`check_recorded_id`]。拼路径只在 [`repository_state_storage_dir`] 一处，它不信已经登记的编号。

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
    match safe {
        true => Ok(()),
        false => Err(id_refused(
            repo_id,
            "只能是字母、数字、-、_ 和 .，以字母或数字开头，最多 255 个",
        )),
    }
}

/// 文件夹里带着的编号能不能用。以前的版本没有核对过编号，移除登记以后要能重新加回来，所以只挡一眼就不是名字的；
/// 当不了文件夹名的由 [`repository_state_storage_dir`] 换掉。
pub(in super::super) fn check_recorded_id(repo_id: &str) -> Result<(), String> {
    let safe = !repo_id.trim().is_empty()
        && repo_id.len() <= LONGEST_ID
        && !matches!(repo_id, "." | "..")
        && !repo_id.contains(['/', '\\'])
        && !repo_id.contains(char::is_control);
    match safe {
        true => Ok(()),
        false => Err(id_refused(
            repo_id,
            "不能有路径分隔符和控制字符，最多 255 个字节",
        )),
    }
}

fn id_refused(repo_id: &str, rule: &str) -> String {
    crate::app_log!(
        "warn",
        "repository.management",
        "repositoryIdRefused",
        "资源库编号不能用，没有登记。",
        serde_json::json!({ "repoId": safe_prefix(repo_id, 80) })
    );
    format!("资源库编号「{}」不能用：{rule}", safe_prefix(repo_id, 80))
}

/// 比较编号用的写法，不分大小写。
pub(in super::super) fn repository_id_key(repo_id: &str) -> String {
    repo_id.to_lowercase()
}

/// 没有指定编号时起一个：名字和路径里的字母数字。
///
/// 有别的文字的（会被丢掉，`D:\\音乐` 和 `D:\\图片` 就一样了）、太长的、和登记着的撞上的，接上路径的指纹。原来的资源库现在
/// 看不到也算撞上。
///
/// 以前的规则起的编号，已经有记录按它存着、又没有被占的，照旧用，标签和评分才对得上。记录在文件夹里的由 `known` 告诉；
/// 来源资源库的在服务目录的状态文件夹里，认它写着的位置，写着别的位置的不接。
pub(in super::super) fn new_repository_id(
    service_root: &Path,
    registry: &Connection,
    name: &str,
    path: &str,
    repo_root: &Path,
    known: Option<&str>,
) -> Result<String, String> {
    let slug = slugify_repo_id(name, path);
    let mut free = match known == Some(&slug) {
        true => Some(true),
        false => state_kept_for(service_root, &slug, repo_root),
    }
    .map(|own| own && check_recorded_id(&slug).is_ok())
    .unwrap_or_else(|| {
        name.is_ascii()
            && path.is_ascii()
            && slug.len() <= LONGEST_SLUG
            && check_repository_id(&slug).is_ok()
    });
    for (id, _, registered) in registered_places(registry)? {
        if repository_id_key(&id) != slug {
            continue;
        }
        // 就是这个位置的，照旧用它自己的。
        if id == slug && same_place(Path::new(&registered), repo_root) {
            return Ok(slug);
        }
        free = false;
    }
    Ok(match free {
        true => slug,
        false => fingerprinted_repository_id(name, path),
    })
}

/// 状态文件夹里留着的 `slug` 是不是这个位置的。没有留下、看不出是哪里的为空。
fn state_kept_for(service_root: &Path, slug: &str, repo_root: &Path) -> Option<bool> {
    let folder = match slug.is_empty() {
        true => return None,
        false => repository_state_storage_dir(service_root, slug),
    };
    // 状态文件夹不对的已经记了日志，换一个编号就不用它。
    let Ok(folder) = folder else {
        return Some(false);
    };
    match read_repository_metadata(&folder.join(REPO_META_DIR)) {
        Ok(metadata) => {
            let metadata = metadata?;
            let place = metadata.root_path?;
            Some(metadata.repo_id == slug && same_place(Path::new(&place), repo_root))
        }
        Err(error) => {
            crate::app_log!(
                "warn",
                "repository.storage",
                "stateMetadataUnreadable",
                "状态文件夹里的元数据读不出来，不知道是哪个资源库的。",
                serde_json::json!({ "path": folder.to_string_lossy(), "error": error })
            );
            None
        }
    }
}

/// 登记表里每个资源库的编号、名字和位置。
pub(super) fn registered_places(
    registry: &Connection,
) -> Result<Vec<(String, String, String)>, String> {
    registry
        .prepare("SELECT repo_id, name, path FROM repositories")
        .and_then(|mut query| {
            query
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
                .collect()
        })
        .map_err(db_error)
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
/// 以前没有核对过编号，登记表里可能有不合规的。还是单独一段名字的照旧用，别的系统上不能用的名字（`a:b`）以前已经在
/// 这里建了文件夹的也照旧用；剩下的换成编号的指纹，这样的库照样打得开、删得掉，它以前指着的地方不碰。下划线开头的
/// 名字新编号起不出来，不会撞上。
pub(in super::super) fn repository_state_storage_dir(
    service_root: &Path,
    repo_id: &str,
) -> Result<PathBuf, String> {
    let root = repository_state_storage_root(service_root);
    let one_name = !repo_id.is_empty()
        && repo_id.trim() == repo_id
        && !repo_id.starts_with('.')
        && !is_too_long(repo_id)
        && entry_name_problem(repo_id).is_none()
        || is_own_folder(&root, repo_id);
    let folder = match one_name {
        true => root.join(repo_id),
        false => root.join(format!("_{}", sha256_hex(&[repo_id.as_bytes()]))),
    };
    check_state_storage_dir(&root, &folder)?;
    Ok(folder)
}

/// `root` 下面是不是真有一个文件夹就叫这个编号。只看一段名字，盘符和末尾的点指到别的文件夹时不算。
fn is_own_folder(root: &Path, repo_id: &str) -> bool {
    let mut parts = Path::new(repo_id).components();
    let one = matches!(
        (parts.next(), parts.next()),
        (Some(std::path::Component::Normal(name)), None) if name == repo_id
    );
    let own = || {
        let folder = root.join(repo_id);
        let real = folder.canonicalize().ok()?;
        let inside = !fs::symlink_metadata(&folder).ok()?.is_symlink()
            && real.parent()? == root.canonicalize().ok()?;
        Some(inside && real.file_name()? == repo_id && real.is_dir())
    };
    one && own() == Some(true)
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
    fn an_old_id_from_a_folder_may_be_any_name() {
        for id in ["音乐", "a:b", "con", "a.", "-a", "_a"] {
            assert_eq!(check_recorded_id(id), Ok(()), "{id}");
        }
        for id in [
            "",
            " ",
            ".",
            "..",
            "../a",
            "a/b",
            "a\\b",
            "a\0",
            &"a".repeat(256),
        ] {
            assert!(check_recorded_id(id).is_err(), "{id:?}");
        }
    }

    #[test]
    fn a_made_up_id_is_always_usable() {
        let registry = Connection::open_in_memory().unwrap();
        registry.execute_batch(REGISTRY_SCHEMA_SQL).unwrap();
        let new_repository_id = |name: &str, path: &str, known: Option<&str>| {
            new_repository_id(
                Path::new("/没有"),
                &registry,
                name,
                path,
                Path::new(path),
                known,
            )
            .unwrap()
        };
        let long = "/very/long".repeat(100);
        for (name, path) in [
            ("Music", "/data/music"),
            ("音乐", "/音乐"),
            ("con", ""),
            ("Deep", long.as_str()),
            ("", ""),
        ] {
            let id = new_repository_id(name, path, None);
            assert_eq!(check_repository_id(&id), Ok(()), "{id}");
        }
        assert_eq!(
            new_repository_id("Music", "/data/music", None),
            "music--data-music"
        );
        for (one, other) in [
            (("", "D:\\音乐"), ("", "D:\\图片")),
            (("a", "/甲"), ("a", "/乙")),
        ] {
            assert_ne!(
                new_repository_id(one.0, one.1, None),
                new_repository_id(other.0, other.1, None)
            );
        }
        assert_eq!(new_repository_id("", "D:\\音乐", Some("d")), "d");
        assert_ne!(new_repository_id("", "D:\\音乐", Some("other")), "d");

        // 撞上登记着的就换，那个位置现在在不在都一样；就是那个位置的照旧。
        registry
            .execute(
                "INSERT INTO repositories (repo_id, name, path, backend_plugin_id, status, created_at, updated_at)
                 VALUES ('a--gone-a', '', '/gone/a', '', '', '', '')",
                [],
            )
            .unwrap();
        assert_eq!(new_repository_id("a", "/gone/a", None), "a--gone-a");
        assert_ne!(new_repository_id("a", "/gone-a", None), "a--gone-a");
        assert_ne!(
            new_repository_id("a", "/gone-a", Some("a--gone-a")),
            "a--gone-a"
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
        #[cfg(unix)]
        {
            assert_ne!(
                root.join("a:b"),
                repository_state_storage_dir(&service, "a:b").unwrap()
            );
            fs::create_dir_all(root.join("a:b")).unwrap();
            assert_eq!(
                root.join("a:b"),
                repository_state_storage_dir(&service, "a:b").unwrap()
            );
        }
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
