//! 资源库的本机编号：什么样的能用、怎么起，和它在服务目录里对应哪个文件夹。
//!
//! 编号会当文件夹名用，又能从别处来（来源插件、请求、文件夹里写着的库内编号），所以收进来以前都过
//! [`check_repository_id`]；沿用库内编号的放宽到 [`usable_recorded_id`]。拼路径只在 [`repository_state_storage_dir`] 一处，它不信已经登记的编号。

use super::*;

/// 编号最多这么多字节，各系统一个文件夹名都放得下。
const LONGEST_ID: usize = 255;
/// 自己起的编号最多这么长，再长就截断，后面接上路径的指纹。编号会当服务目录里的文件夹名，SQLite 在 Windows 上打不开
/// 超过 260 个字的路径，所以不能由着路径长。
const LONGEST_SLUG: usize = 48;
/// 以前截断的长度。那样起的编号已经用着，要认得回来。
const FORMER_LONGEST_SLUG: usize = 120;
/// 编号比这长的，它在服务目录里的文件夹改用编号的指纹做名字。自己起的不会到这么长。
const LONGEST_FOLDER: usize = 80;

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

/// 文件夹里写着的库内编号能不能也当本机编号。以前的版本没有核对过编号，移除登记以后加回来要还是原来那个，所以只挡一眼就
/// 不是名字的；当不了文件夹名的由 [`repository_state_storage_dir`] 换掉。
fn usable_recorded_id(repo_id: &str) -> bool {
    !repo_id.trim().is_empty()
        && repo_id.len() <= LONGEST_ID
        && !matches!(repo_id, "." | "..")
        && !repo_id.contains(['/', '\\'])
        && !repo_id.contains(char::is_control)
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

/// 没有指定编号时起一个，已经登记的（不分大小写，那个资源库现在看不看得到都算）不会再用。
///
/// 依次是：文件夹里写着的库内编号；名字和路径里的字母数字，有别的文字的（会被丢掉，`D:\\音乐` 和 `D:\\图片` 就一样了）
/// 和太长的不用；最后是接上路径指纹的。
///
/// 来源资源库的记录在服务目录的状态文件夹里，按以前的规则起的编号存着（不限长的，或者截得比现在长、接上指纹的），认它
/// 写着的位置：是这里的照旧用，标签和评分才对得上；写着别的位置的不接。
pub(in super::super) fn new_repository_id(
    service_root: &Path,
    registry: &Connection,
    name: &str,
    path: &str,
    repo_root: &Path,
    written: Option<&str>,
) -> Result<String, String> {
    let taken = registered_ids(registry)?;
    let free = |id: &str| !taken.contains(&repository_id_key(id));
    if let Some(written) = written.filter(|id| usable_recorded_id(id) && free(id)) {
        return Ok(written.to_string());
    }
    let slug = slugify_repo_id(name, path);
    let suits = match state_kept_for(service_root, &slug, repo_root) {
        Some(own) => own && usable_recorded_id(&slug),
        None => {
            name.is_ascii()
                && path.is_ascii()
                && slug.len() <= LONGEST_SLUG
                && check_repository_id(&slug).is_ok()
        }
    };
    if suits && free(&slug) {
        return Ok(slug);
    }
    let former = marked_id(name, path, FORMER_LONGEST_SLUG);
    if state_kept_for(service_root, &former, repo_root) == Some(true) && free(&former) {
        return Ok(former);
    }
    // 指纹只看名字和路径：同一个位置移除以后再加，还是原来那个。
    let marked = marked_id(name, path, LONGEST_SLUG);
    let mut id = marked.clone();
    let mut again = 1;
    while !free(&id) {
        again += 1;
        id = format!("{marked}-{again}");
    }
    Ok(id)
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
            Some(metadata.repo_id.as_str() == slug && same_place(Path::new(&place), repo_root))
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

/// 登记着的本机编号，位置上换成了别的资源库、收着的也算，写成比较用的样子。
fn registered_ids(registry: &Connection) -> Result<HashSet<String>, String> {
    registry
        .prepare(
            "SELECT repo_id FROM repositories UNION SELECT repo_id FROM displaced_repositories",
        )
        .and_then(|mut query| {
            query
                .query_map([], |row| Ok(repository_id_key(&row.get::<_, String>(0)?)))?
                .collect()
        })
        .map_err(db_error)
}

/// 带着路径指纹的编号，不同的位置不会一样。前面的字母数字最多留 `longest` 个，只是给人看的。
fn marked_id(name: &str, path: &str, longest: usize) -> String {
    let slug = slugify_repo_id(name, path);
    let mark = sha256_hex(&[name.as_bytes(), path.as_bytes()]);
    let kept = safe_prefix(&slug, longest).trim_matches('-');
    format!("repo-{kept}-{}", safe_prefix(&mark, 16)).replace("--", "-")
}

pub(in super::super) fn repository_state_storage_root(service_root: &Path) -> PathBuf {
    service_root.join("repositories")
}

/// 这个资源库在服务目录里的文件夹，一定是 `repositories/` 下面的一层，而且不是链接。
///
/// 以前没有核对过编号，登记表里可能有不合规的。还是单独一段名字、也不太长（[`LONGEST_FOLDER`]）的照旧用；不是这样，但是
/// 以前已经在这里建了文件夹的也照旧用。剩下的换成编号的指纹，这样的库照样打得开、删得掉，它以前指着的地方不碰。
/// 下划线开头的名字新编号起不出来，不会撞上。
pub(in super::super) fn repository_state_storage_dir(
    service_root: &Path,
    repo_id: &str,
) -> Result<PathBuf, String> {
    let root = repository_state_storage_root(service_root);
    let one_name = !repo_id.is_empty()
        && repo_id.trim() == repo_id
        && !repo_id.starts_with('.')
        && repo_id.len() <= LONGEST_FOLDER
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
            assert!(usable_recorded_id(id), "{id}");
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
            assert!(!usable_recorded_id(id), "{id:?}");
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
            // 就是文件夹名，不用再换成指纹的。
            assert!(id.len() <= LONGEST_FOLDER, "{id}");
        }
        // 太长的，只在末尾不同也不一样；再起一次还是那个。
        let ends = ["/甲", "/乙", "/one", "/two"].map(|end| format!("{long}{end}"));
        let ids = ends
            .each_ref()
            .map(|path| new_repository_id("Deep", path, None));
        assert_eq!(ids.iter().collect::<HashSet<_>>().len(), ends.len());
        assert_eq!(new_repository_id("Deep", &ends[0], None), ids[0]);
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
        for written in ["d", "other", "音乐"] {
            assert_eq!(new_repository_id("", "D:\\音乐", Some(written)), written);
        }

        // 撞上登记着的就换，不分大小写；指纹也撞上就加序号。
        let register = |id: &str| {
            registry
                .execute(
                    "INSERT INTO repositories (repo_id, name, path, backend_plugin_id, status, created_at, updated_at)
                     VALUES (?1, '', ?1, '', '', '', '')",
                    [id],
                )
                .unwrap();
        };
        register("A--gone-a");
        let marked = new_repository_id("a", "/gone/a", Some("a--gone-a"));
        assert_ne!(marked.to_lowercase(), "a--gone-a");
        assert_eq!(new_repository_id("a", "/gone/a", None), marked);
        register(&marked);
        assert_eq!(
            new_repository_id("a", "/gone/a", None),
            format!("{marked}-2")
        );
        for written in ["../a", "", "a/b"] {
            let id = new_repository_id("a", "/b", Some(written));
            assert_eq!(check_repository_id(&id), Ok(()));
        }
    }

    /// 以前起的长编号，记录还在服务目录里的认得回来，用的还是原来那个文件夹；写着别的位置的不接。
    #[test]
    fn a_long_id_from_before_is_found_again() {
        let service = test_support::unique_temp_dir("long-id");
        let registry = Connection::open_in_memory().unwrap();
        registry.execute_batch(REGISTRY_SCHEMA_SQL).unwrap();
        let place = service.join("素材");
        fs::create_dir_all(&place).unwrap();
        let new_id = |path: &str| {
            new_repository_id(&service, &registry, "Deep", path, &place, None).unwrap()
        };
        let plain = "/very/long".repeat(10);
        let longer = "/very/long".repeat(30);
        for (path, old) in [
            (&plain, slugify_repo_id("Deep", &plain)),
            (&longer, marked_id("Deep", &longer, FORMER_LONGEST_SLUG)),
        ] {
            assert!(old.len() > LONGEST_FOLDER);
            let now = new_id(path);
            assert!(now.len() <= LONGEST_FOLDER);
            let folder = repository_state_storage_root(&service).join(&old);
            assert_ne!(
                repository_state_storage_dir(&service, &old),
                Ok(folder.clone())
            );
            let meta = folder.join(REPO_META_DIR);
            fs::create_dir_all(&meta).unwrap();
            assert_eq!(repository_state_storage_dir(&service, &old), Ok(folder));
            for (written, expected) in [(&place, &old), (&service, &now)] {
                let id = LibraryId::written(old.as_str());
                let config = serde_json::json!({});
                write_repository_metadata(&meta, &id, "Deep", written, "x", &config, None).unwrap();
                assert_eq!(&new_id(path), expected);
            }
        }
        fs::remove_dir_all(service).unwrap();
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
            &"a".repeat(255),
        ] {
            let folder = repository_state_storage_dir(&service, id).unwrap();
            assert_eq!(folder.parent(), Some(root.as_path()), "{id:?}");
            let name = folder.file_name().unwrap().to_str().unwrap();
            assert_eq!(entry_name_problem(name), None, "{id:?}");
            assert!(name.len() <= LONGEST_FOLDER, "{id:?}");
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
