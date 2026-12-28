//! 同一个位置上换成了别的资源库：登记认的是哪一个资源库，不是哪条路径。删除、来源、搬家和同步到一半的都在这里；
//! 监视规则的在 `gather/tests/watch_replaced.rs`。

use super::*;
use crate::services::plugin_permissions::{LibraryOwner, LibraryOwners};

struct Drives {
    state: RepositoryState,
    root: PathBuf,
}

impl Drop for Drives {
    fn drop(&mut self) {
        test_support::set_test_disks(&[]);
        let _ = fs::remove_dir_all(&self.root);
    }
}

impl Drives {
    fn new(label: &str) -> Self {
        let (state, root, _, _) = create_test_state(label);
        install_local_filesystem_test_plugin(&state);
        Self { state, root }
    }

    /// 别处建好的资源库，里面有一个写着 `content` 的文件。
    fn library(&self, name: &str, id: &str, content: &str) -> PathBuf {
        let folder = self.root.join(name);
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("a.txt"), content).unwrap();
        let backend = RepositoryBackendRecord {
            plugin_id: LOCAL_FILESYSTEM_PLUGIN_ID.to_string(),
            config: serde_json::json!({}),
        };
        let seed = RepositorySeed {
            repo_id: id,
            library_id: &LibraryId::written(id),
            name,
            root_path: "",
            status: "ready",
        };
        initialize_repository_directory(&self.state.root, &folder, &seed, &backend).unwrap();
        // 下一个的创建时间不会一样。
        std::thread::sleep(Duration::from_millis(2));
        folder
    }

    fn attach(&self, folder: &Path) -> RepositorySummary {
        let path = folder.to_string_lossy().to_string();
        let request = RepositoryFolderRequest { path };
        let opened = self.state.attach_repository_folder(request);
        opened.unwrap().repository
    }

    fn listed(&self) -> Vec<(String, PathBuf)> {
        let listed = self.state.list_repositories().unwrap().into_iter();
        listed
            .map(|one| (one.repo_id, PathBuf::from(one.path)))
            .collect()
    }

    fn delete(
        &self,
        confirmed: &RepositorySummary,
        mode: RepositoryDeleteMode,
    ) -> Result<(), String> {
        self.state.delete_repository(RepositoryDeleteRequest {
            repo_id: confirmed.repo_id.clone(),
            mode,
            library: confirmed.library.clone(),
        })
    }

    fn displaced(&self) -> i64 {
        let registry = Connection::open(&self.state.registry_path).unwrap();
        let count = "SELECT COUNT(*) FROM displaced_repositories";
        registry.query_row(count, [], |row| row.get(0)).unwrap()
    }
}

fn swap(place: &Path, aside: &Path, newcomer: &Path) {
    fs::rename(place, aside).unwrap();
    fs::rename(newcomer, place).unwrap();
}

fn metadata_file(folder: &Path) -> PathBuf {
    repository_meta_dir(folder).join(REPO_METADATA_FILE_NAME)
}

fn edit_metadata(folder: &Path, edit: impl FnOnce(&mut serde_json::Value)) {
    let raw = fs::read_to_string(metadata_file(folder)).unwrap();
    let mut metadata = serde_json::from_str(&raw).unwrap();
    edit(&mut metadata);
    fs::write(metadata_file(folder), metadata.to_string()).unwrap();
}

const EVERY_KIND: [RepositoryDeleteMode; 2] = [
    RepositoryDeleteMode::DeleteMetadata,
    RepositoryDeleteMode::DeleteFolder,
];

/// 确认框里是 A，位置上已经换成了 B：编号一不一样、中间读没读过登记，都不删 B。
#[test]
fn deleting_a_replaced_library_never_touches_the_newcomer() {
    for (other_id, read_first) in [("b", true), ("b", false), ("a", true), ("a", false)] {
        let drives = Drives::new("replaced-delete");
        let place = drives.library("库", "a", "甲");
        let confirmed = drives.attach(&place);
        let newcomer = drives.library("新来的", other_id, "乙");
        let before = fs::read_to_string(metadata_file(&newcomer)).unwrap();
        swap(&place, &drives.root.join("挪开"), &newcomer);
        if read_first {
            let listed = drives.listed();
            assert_eq!(listed.len(), 1, "{listed:?}");
            assert_eq!(listed[0].1, place);
            assert_ne!(listed[0].0, confirmed.repo_id, "换上来的有自己的编号");
        }
        for mode in EVERY_KIND {
            let error = drives.delete(&confirmed, mode).unwrap_err();
            assert!(error.contains("没有删除"), "{error}");
            assert_eq!(fs::read_to_string(place.join("a.txt")).unwrap(), "乙");
            assert_eq!(fs::read_to_string(metadata_file(&place)).unwrap(), before);
        }
        // 换上来的自己能删。
        let now = drives.state.list_repositories().unwrap().remove(0);
        drives
            .delete(&now, RepositoryDeleteMode::DeleteFolder)
            .unwrap();
        assert!(!place.exists());
    }
}

/// 没写明是哪一个的、写着别的的都拒绝，登记和文件夹都不动；只移除登记不用写。
#[test]
fn a_delete_request_must_say_which_library() {
    let drives = Drives::new("replaced-delete-stamp");
    let place = drives.library("库", "a", "甲");
    let confirmed = drives.attach(&place);
    let stamp = confirmed.library.clone().unwrap();
    let wrong = |library_id: &str, created_at: &str| {
        Some(LibraryStamp {
            library_id: library_id.to_string(),
            created_at: created_at.to_string(),
        })
    };
    for library in [
        None,
        wrong(&stamp.library_id, ""),
        wrong(&stamp.library_id, "2020-01-01T00:00:00Z"),
        wrong("b", &stamp.created_at),
    ] {
        let mut request = confirmed.clone();
        request.library = library;
        for mode in EVERY_KIND {
            assert!(drives.delete(&request, mode).is_err());
        }
        assert!(metadata_file(&place).is_file());
        assert_eq!(drives.listed().len(), 1);
    }
    let mut request = confirmed;
    request.library = None;
    drives
        .delete(&request, RepositoryDeleteMode::RecordOnly)
        .unwrap();
    assert!(drives.listed().is_empty() && metadata_file(&place).is_file());
}

/// 两个 U 盘轮流插在同一个位置：各用各的登记，列表里只有现在在那里的，换几次都认得回来。
#[test]
fn libraries_taking_turns_at_one_place_keep_their_own_entries() {
    for other_id in ["b", "a"] {
        let drives = Drives::new("replaced-turns");
        let place = drives.library("盘", "a", "甲");
        let first = drives.attach(&place).repo_id;
        let aside = drives.root.join("抽屉");
        let newcomer = drives.library("另一个盘", other_id, "乙");
        swap(&place, &aside, &newcomer);
        let second = drives.listed()[0].0.clone();
        assert_ne!(first, second);
        let error = drives.state.load_snapshot(&first).unwrap_err();
        assert!(error.contains("那里现在是另一个资源库"), "{error}");
        let new_library = RepositoryMutationRequest {
            repo_id: Some(first.clone()),
            name: "占它编号的".to_string(),
            path: drives.root.join("c").to_string_lossy().to_string(),
            backend_plugin_id: None,
            backend_config: None,
            skip_initial_sync: true,
        };
        assert!(drives.state.create_repository(new_library).is_err());

        let shelf = drives.root.join("架子");
        for _ in 0..2 {
            swap(&place, &shelf, &aside);
            assert_eq!(drives.listed(), [(first.clone(), place.clone())]);
            assert!(drives.state.load_snapshot(&first).is_ok());
            swap(&place, &aside, &shelf);
            // 直接用编号来问也认得出，不用先读列表。
            assert!(drives.state.load_snapshot(&second).is_ok());
            assert_eq!(drives.listed(), [(second.clone(), place.clone())]);
        }
        assert_eq!(drives.displaced(), 1);

        // 换了位置加回来的，还是原来那一条。
        assert_eq!(drives.attach(&aside).repo_id, first);
        assert_eq!(drives.displaced(), 0);
        assert_eq!(drives.listed().len(), 2);
    }
}

/// 换上来的登记移除以后，原来那个回到原处也接得上。
#[test]
fn a_library_returns_after_the_newcomer_was_removed() {
    let drives = Drives::new("replaced-returns");
    let place = drives.library("盘", "a", "甲");
    let first = drives.attach(&place).repo_id;
    let aside = drives.root.join("抽屉");
    let newcomer = drives.library("另一个盘", "b", "乙");
    swap(&place, &aside, &newcomer);
    let now = drives.state.list_repositories().unwrap().remove(0);
    drives
        .delete(&now, RepositoryDeleteMode::RecordOnly)
        .unwrap();
    assert!(drives.listed().is_empty());
    fs::remove_dir_all(&place).unwrap();
    fs::rename(&aside, &place).unwrap();
    assert_eq!(drives.listed(), [(first, place)]);
}

/// 换上来的照它自己的来源打开；谁能用它的插件权限也照它自己的来源，不沿用原来那个的。
#[test]
fn a_newcomer_uses_its_own_source() {
    let drives = Drives::new("replaced-source");
    let place = drives.library("盘", "a", "甲");
    let first = drives.attach(&place).repo_id;
    assert_eq!(drives.state.of_library(&first), Ok(LibraryOwner::Local));
    let newcomer = drives.library("网易云", "b", "乙");
    edit_metadata(&newcomer, |metadata| {
        metadata["backendPluginId"] = serde_json::json!(NETEASE_CLOUD_MUSIC_PLUGIN_ID);
        metadata["backendConfig"] = serde_json::json!({ "accountId": "7" });
    });
    let aside = drives.root.join("抽屉");
    swap(&place, &aside, &newcomer);
    assert!(drives.state.of_library(&first).is_err());
    let second = drives.listed()[0].0.clone();
    let owner = LibraryOwner::Plugin(NETEASE_CLOUD_MUSIC_PLUGIN_ID.to_string());
    assert_eq!(drives.state.of_library(&second), Ok(owner));
    let record = drives.state.load_repository_record(&second).unwrap();
    assert_eq!(record.backend_record.config["accountId"], "7");
    assert_eq!(record.summary.name, "网易云");

    // 原来的回来，还是原来的来源。
    swap(&place, &drives.root.join("架子"), &aside);
    assert_eq!(drives.state.of_library(&first), Ok(LibraryOwner::Local));
}

/// `repository.json` 丢了、写到一半、没有创建时间、被别的电脑补写成新的时间：都还是它，不当成换了。
#[test]
fn a_rewritten_metadata_file_is_not_another_library() {
    let drives = Drives::new("replaced-not");
    let place = drives.library("库", "a", "甲");
    let first = drives.attach(&place);
    let created = first.library.clone().unwrap().created_at;
    let whole = fs::read_to_string(metadata_file(&place)).unwrap();
    let written = || {
        let metadata = read_repository_metadata(&repository_meta_dir(&place));
        metadata.unwrap().unwrap().created_at
    };
    let still = |case: &str| {
        let listed = drives.state.list_repositories().unwrap();
        assert_eq!(listed.len(), 1, "{case}");
        assert_eq!(listed[0].repo_id, first.repo_id, "{case}");
        let id = |one: &RepositorySummary| one.library.clone().unwrap().library_id;
        assert_eq!(id(&listed[0]), id(&first), "{case}");
        assert_eq!(drives.displaced(), 0, "{case}");
    };

    fs::write(metadata_file(&place), half(&whole)).unwrap();
    still("写到一半");
    fs::write(metadata_file(&place), "").unwrap();
    still("空的");
    fs::remove_file(metadata_file(&place)).unwrap();
    still("丢了");
    assert_eq!(written(), Some(created.clone()), "补写的是原来的时间");
    edit_metadata(&place, |metadata| {
        metadata.as_object_mut().unwrap().remove("createdAt");
    });
    still("没有创建时间");
    edit_metadata(&place, |metadata| {
        metadata["createdAt"] = serde_json::json!("2031-01-01T00:00:00Z");
    });
    still("别的电脑补写过");
    drives.state.load_snapshot(&first.repo_id).unwrap();

    // 连数据库一起没了，在这台电脑上重建出来的还是它。
    fs::write(metadata_file(&place), &whole).unwrap();
    fs::remove_dir_all(repository_meta_dir(&place)).unwrap();
    still("重建");
    assert_eq!(written(), Some(created));
    drives
        .delete(&first, RepositoryDeleteMode::DeleteMetadata)
        .unwrap();
}

/// 登记表和元数据都没有创建时间的旧库：补写不拿现在的时间顶。
#[test]
fn an_undated_library_is_not_given_a_new_date() {
    let drives = Drives::new("replaced-undated");
    let place = drives.library("库", "a", "甲");
    edit_metadata(&place, |metadata| {
        let metadata = metadata.as_object_mut().unwrap();
        metadata.remove("createdAt");
        metadata.remove("rootPath");
    });
    let database = repository_meta_dir(&place).join(REPO_DB_FILE_NAME);
    let recorded = recorded_libraries(&database).unwrap().remove(0).created_at;
    let first = drives.attach(&place);
    let metadata = read_repository_metadata(&repository_meta_dir(&place));
    assert_eq!(metadata.unwrap().unwrap().created_at, Some(recorded));
    assert_eq!(drives.listed(), [(first.repo_id, place)]);
}

/// 同步盘先送到新的 `repository.json`，`metadata.db` 还是原来的：打得开，不把两个库的记录混在一起；数据库也到了再换。
#[test]
fn a_metadata_file_arriving_before_its_database_still_opens() {
    let drives = Drives::new("replaced-half-synced");
    let place = drives.library("库", "a", "甲");
    let first = drives.attach(&place).repo_id;
    let newcomer = drives.library("新来的", "b", "乙");
    fs::copy(metadata_file(&newcomer), metadata_file(&place)).unwrap();
    assert_eq!(drives.listed(), [(first.clone(), place.clone())]);
    assert!(drives.state.load_snapshot(&first).is_ok());
    let database = |folder: &Path| repository_meta_dir(folder).join(REPO_DB_FILE_NAME);
    let rows = recorded_libraries(&database(&place)).unwrap();
    assert_eq!(rows.len(), 1, "没有往原来的数据库里写新来的");

    // 这时第一次加进来的也打得开。
    let other = RepositoryState::from_root(drives.root.join("另一台电脑"));
    install_local_filesystem_test_plugin(&other);
    let path = place.to_string_lossy().to_string();
    let opened = other.attach_repository_folder(RepositoryFolderRequest { path });
    let there = opened.unwrap().repository.repo_id;
    assert!(other.load_snapshot(&there).is_ok());

    for suffix in ["", "-wal", "-shm"] {
        let name = format!("{REPO_DB_FILE_NAME}{suffix}");
        let _ = fs::remove_file(repository_meta_dir(&place).join(name));
    }
    fs::copy(database(&newcomer), database(&place)).unwrap();
    let now = drives.listed();
    assert_eq!(now.len(), 1);
    assert_ne!(now[0].0, first);
    assert!(drives.state.load_snapshot(&now[0].0).is_ok());
}

fn copy_folder(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        match entry.file_type().unwrap().is_dir() {
            true => copy_folder(&entry.path(), &target),
            false => drop(fs::copy(entry.path(), target).unwrap()),
        }
    }
}

/// 复制了 U 盘上的资源库，拔掉 U 盘再加副本：盘看不到就不是搬家，不顶掉 U 盘上那个，插回来还是它。
#[test]
fn a_copy_never_replaces_the_library_on_an_unplugged_drive() {
    // 拔掉以后，原来挂载的地方是什么样子。
    type Unplugged = fn(&Path);
    let cases: [(&str, Unplugged); 4] = [
        ("挂载目录整个没了", |_| {}),
        ("挂载目录还在、是空的", |mount| {
            fs::create_dir(mount).unwrap()
        }),
        ("插上了别的盘", |mount| {
            fs::create_dir(mount).unwrap();
            test_support::set_test_disks(&[(mount, "别的盘")]);
        }),
        ("读取报错", |mount| {
            fs::write(mount, "不是文件夹").unwrap()
        }),
    ];
    for (case, unplugged) in cases {
        let drives = Drives::new("replaced-unplugged");
        let mount = drives.root.join("U盘");
        fs::create_dir_all(&mount).unwrap();
        test_support::set_test_disks(&[(&mount, "U盘")]);
        let place = drives.library("U盘/素材", "a", "甲");
        let first = drives.attach(&place).repo_id;
        let copy = drives.root.join("副本");
        copy_folder(&place, &copy);

        let pulled = drives.root.join("拔下来的");
        fs::rename(&mount, &pulled).unwrap();
        test_support::set_test_disks(&[]);
        unplugged(&mount);
        let second = drives.attach(&copy).repo_id;
        assert_ne!(first, second, "{case}");
        let registered = drives
            .listed()
            .into_iter()
            .collect::<BTreeMap<String, PathBuf>>();
        assert_eq!(registered[&first], place, "{case}");
        assert_eq!(registered[&second], copy, "{case}");

        match mount.is_dir() {
            true => fs::remove_dir_all(&mount).unwrap(),
            false => drop(fs::remove_file(&mount)),
        }
        fs::rename(&pulled, &mount).unwrap();
        test_support::set_test_disks(&[(&mount, "U盘")]);
        assert!(drives.state.load_snapshot(&first).is_ok(), "{case}");
        assert_eq!(drives.listed().len(), 2, "{case}");
    }
}

/// 盘认不出标识（有些网络盘）时，文件夹没了也不敢说是搬家。
#[test]
fn a_move_on_an_unrecognized_drive_joins_as_another_library() {
    let drives = Drives::new("replaced-unknown-drive");
    let mount = drives.root.join("网络盘");
    fs::create_dir_all(&mount).unwrap();
    test_support::set_test_disks(&[(&mount, "")]);
    let place = drives.library("网络盘/素材", "a", "甲");
    let first = drives.attach(&place).repo_id;
    let away = mount.join("改了名");
    fs::rename(&place, &away).unwrap();
    assert_ne!(drives.attach(&away).repo_id, first);
    assert_eq!(drives.listed().len(), 2);
}

/// 盘还在、只是文件夹没了的才是搬家：在盘上挪了地方、挪到别的盘、盘换了盘符。
#[test]
fn a_library_that_really_moved_keeps_its_entry() {
    let drives = Drives::new("replaced-moved");
    let mount = drives.root.join("U盘");
    fs::create_dir_all(&mount).unwrap();
    test_support::set_test_disks(&[(&mount, "U盘")]);
    let place = drives.library("U盘/素材/里面", "a", "甲");
    let first = drives.attach(&place).repo_id;

    let renamed = mount.join("改了名");
    fs::rename(&place, &renamed).unwrap();
    fs::remove_dir(mount.join("素材")).unwrap();
    assert_eq!(drives.attach(&renamed).repo_id, first);

    let elsewhere = drives.root.join("别的盘上");
    fs::rename(&renamed, &elsewhere).unwrap();
    assert_eq!(drives.attach(&elsewhere).repo_id, first);
    fs::rename(&elsewhere, &renamed).unwrap();
    assert_eq!(drives.attach(&renamed).repo_id, first);

    let remounted = drives.root.join("换了盘符");
    fs::rename(&mount, &remounted).unwrap();
    test_support::set_test_disks(&[(&remounted, "U盘")]);
    // 同一块盘上的副本不是它，原来那个文件夹还在盘上。
    let copy = remounted.join("副本");
    copy_folder(&remounted.join("改了名"), &copy);
    let second = drives.attach(&copy).repo_id;
    assert_ne!(second, first);
    drives
        .state
        .delete_repository(RepositoryDeleteRequest {
            repo_id: second,
            mode: RepositoryDeleteMode::RecordOnly,
            library: None,
        })
        .unwrap();
    assert_eq!(
        drives.attach(&remounted.join("改了名")).repo_id,
        first,
        "就是原来那个文件夹"
    );
    assert_eq!(drives.listed().len(), 1);
}

/// 重定向认的也是哪一个资源库：编号一样、创建时间不一样的不行。
#[test]
fn relocating_needs_the_same_library() {
    let drives = Drives::new("replaced-relocate");
    let place = drives.library("库", "a", "甲");
    let first = drives.attach(&place).repo_id;
    let other = drives.library("同编号的", "a", "乙");
    let relocate = |path: &Path| {
        let path = path.to_string_lossy().to_string();
        let repo_id = first.clone();
        let request = RepositoryRelocateRequest { repo_id, path };
        drives.state.relocate_repository(request)
    };
    assert!(relocate(&other).unwrap_err().contains("different"));
    let away = drives.root.join("搬走");
    fs::rename(&place, &away).unwrap();
    assert_eq!(relocate(&away).unwrap().repository.repo_id, first);
}

/// 文件夹里的全部东西和内容，看有没有被写过。
fn contents(folder: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut found = BTreeMap::new();
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.insert(path.clone(), Vec::new());
            found.extend(contents(&path));
        } else {
            found.insert(path.clone(), fs::read(&path).unwrap());
        }
    }
    found
}

/// 同一个位置换成了没有资源库的盘，或者盘认不出标识：不往里写任何东西，删除也拒绝；再加一次是新的资源库，盘插回来还是原来那个。
#[test]
fn a_place_without_library_data_is_left_alone_unless_the_drive_is_known() {
    for (before, after) in [("U盘", "别的盘"), ("U盘", ""), ("", "")] {
        let drives = Drives::new("replaced-blank");
        let mount = drives.root.join("盘");
        fs::create_dir(&mount).unwrap();
        test_support::set_test_disks(&[(&mount, before)]);
        let place = drives.library("盘/素材", "a", "甲");
        let confirmed = drives.attach(&place);
        let first = confirmed.repo_id.clone();
        let pulled = drives.root.join("拔下来的");
        fs::rename(&mount, &pulled).unwrap();
        fs::create_dir_all(&place).unwrap();
        fs::write(place.join("别人的.txt"), "乙").unwrap();
        test_support::set_test_disks(&[(&mount, after)]);
        let untouched = contents(&mount);

        for _ in 0..2 {
            let listed = drives.state.list_repositories().unwrap();
            assert_eq!(listed.len(), 1);
            assert_eq!(
                (listed[0].repo_id.as_str(), listed[0].status.as_str()),
                (first.as_str(), "missing")
            );
            assert!(drives.state.load_snapshot(&first).is_err());
            let request = SyncRequest {
                repo_id: first.clone(),
            };
            assert!(drives.state.sync_repository(request).is_err());
            assert!(drives.state.list_watch_rules(&first).is_err());
            for mode in EVERY_KIND {
                assert!(drives.delete(&confirmed, mode).is_err());
            }
            assert_eq!(contents(&mount), untouched, "{before} {after}");
        }

        let second = drives.attach(&place).repo_id;
        assert_ne!(second, first);
        assert_eq!(drives.listed(), [(second.clone(), place.clone())]);
        assert!(drives.state.load_snapshot(&second).is_ok());

        fs::rename(&mount, drives.root.join("换下来的")).unwrap();
        fs::rename(&pulled, &mount).unwrap();
        test_support::set_test_disks(&[(&mount, before)]);
        assert_eq!(drives.listed(), [(first, place)]);
    }
}

/// 以前的登记没有记过盘和创建时间：认出是它才补记，之后数据丢了照旧重建；还没补记过就丢了的不重建。
#[test]
fn an_older_entry_learns_its_drive_only_when_recognized() {
    let drives = Drives::new("replaced-older-entry");
    let place = drives.library("库", "a", "甲");
    let first = drives.attach(&place).repo_id;
    let registry = Connection::open(&drives.state.registry_path).unwrap();
    let forget = || {
        registry
            .execute(
                "UPDATE repositories SET library_created_at = NULL, library_db_created_at = NULL,
                   library_volume = NULL, library_volume_path = NULL",
                [],
            )
            .unwrap()
    };
    let status = || drives.state.list_repositories().unwrap()[0].status.clone();
    forget();
    let aside = drives.root.join("元数据");
    fs::rename(repository_meta_dir(&place), &aside).unwrap();
    assert_eq!(status(), "missing");
    assert!(!repository_meta_dir(&place).exists());
    fs::rename(&aside, repository_meta_dir(&place)).unwrap();
    assert_eq!(status(), "ready");
    fs::remove_dir_all(repository_meta_dir(&place)).unwrap();
    assert_eq!(status(), "ready", "认得出的盘上照旧重建");
    assert!(drives.state.load_snapshot(&first).is_ok());
}

fn database_file(folder: &Path) -> PathBuf {
    repository_meta_dir(folder).join(REPO_DB_FILE_NAME)
}

fn date_database(folder: &Path, created_at: &str) {
    let connection = Connection::open(database_file(folder)).unwrap();
    let update = "UPDATE repositories SET created_at = ?1";
    connection.execute(update, [created_at]).unwrap();
}

/// 编号一样、`metadata.db` 在却读不了：拿不准，不当成换了；换了盘的不打开，也不删。
#[test]
fn an_unreadable_database_leaves_it_undecided() {
    for damage in ["不是数据库", ""] {
        let drives = Drives::new("replaced-unreadable");
        let place = drives.library("库", "a", "甲");
        let confirmed = drives.attach(&place);
        edit_metadata(&place, |metadata| {
            metadata["createdAt"] = serde_json::json!("2031-01-01T00:00:00Z");
        });
        fs::write(database_file(&place), damage).unwrap();
        test_support::set_test_disks(&[(&place, "别的盘")]);
        let untouched = contents(&place);
        let listed = drives.state.list_repositories().unwrap();
        assert_eq!(listed[0].repo_id, confirmed.repo_id);
        assert_eq!(listed[0].status, "missing");
        assert_eq!(drives.displaced(), 0);
        for mode in EVERY_KIND {
            assert!(drives.delete(&confirmed, mode).is_err());
        }
        // 再加一次还是它，照旧没接上。
        let again = drives.attach(&place);
        assert_eq!(again.repo_id, confirmed.repo_id);
        assert_eq!(again.status, "missing");
        assert_eq!(drives.listed(), [(confirmed.repo_id, place.clone())]);
        assert_eq!(drives.displaced(), 0);
        assert_eq!(contents(&place), untouched);
    }
}

/// 写到一半断掉的文件，断在哪个字节都可能。
fn half(whole: &str) -> &[u8] {
    &whole.as_bytes()[..whole.len() / 2]
}

/// 元数据文件读不懂时，新建和添加已有文件夹报一样的错，不登记，也不盖掉它。
#[test]
fn creating_over_unreadable_metadata_is_refused() {
    let drives = Drives::new("replaced-create-unreadable");
    let place = drives.library("库", "a", "甲");
    let whole = fs::read_to_string(metadata_file(&place)).unwrap();
    fs::write(metadata_file(&place), half(&whole)).unwrap();
    let untouched = contents(&place);
    let path = place.to_string_lossy().to_string();
    let created = drives.state.create_repository(RepositoryMutationRequest {
        repo_id: None,
        name: "新的".to_string(),
        path: path.clone(),
        backend_plugin_id: None,
        backend_config: None,
        skip_initial_sync: false,
    });
    let attach = RepositoryFolderRequest { path };
    let attached = drives.state.attach_repository_folder(attach);
    assert_eq!(created.unwrap_err(), attached.unwrap_err());
    assert!(drives.listed().is_empty());
    assert_eq!(contents(&place), untouched);
}

/// 两份创建时间先后被别的电脑补写过：一份一份跟上，还是它。
#[test]
fn both_dates_may_change_one_after_the_other() {
    let drives = Drives::new("replaced-dates");
    let place = drives.library("库", "a", "甲");
    let first = drives.attach(&place).repo_id;
    let date_file = |created_at: &str| {
        edit_metadata(&place, |metadata| {
            metadata["createdAt"] = serde_json::json!(created_at)
        });
    };
    let still = || assert_eq!(drives.listed(), [(first.clone(), place.clone())]);
    date_file("2031-01-01T00:00:00Z");
    still();
    date_database(&place, "2032-01-01T00:00:00Z");
    still();
    date_file("2033-01-01T00:00:00Z");
    still();
    assert_eq!(drives.displaced(), 0);
    let now = drives.state.list_repositories().unwrap().remove(0);
    drives
        .delete(&now, RepositoryDeleteMode::DeleteMetadata)
        .unwrap();

    // 在这台电脑上重建的数据库用登记着的时间，不是补写的。
    let other = drives.library("另一个", "b", "乙");
    let second = drives.attach(&other).repo_id;
    let original = recorded_libraries(&database_file(&other)).unwrap()[0]
        .created_at
        .clone();
    edit_metadata(&other, |metadata| {
        metadata["createdAt"] = serde_json::json!("2031-01-01T00:00:00Z")
    });
    drives.listed();
    fs::remove_file(database_file(&other)).unwrap();
    drives.state.load_snapshot(&second).unwrap();
    let rebuilt = recorded_libraries(&database_file(&other)).unwrap();
    assert_eq!(rebuilt[0].created_at, original);
}

/// 另一个同编号的资源库经同步盘一份一份送到：不管哪份先到、比原来早还是晚，都不会慢慢变成原来那个。
#[test]
fn a_library_arriving_in_pieces_does_not_take_over_the_entry() {
    for (created_at, file_first) in [
        ("2031-01-01T00:00:00Z", true),
        ("2031-01-01T00:00:00Z", false),
        ("2001-01-01T00:00:00Z", true),
        ("2001-01-01T00:00:00Z", false),
    ] {
        let drives = Drives::new("replaced-pieces");
        let place = drives.library("库", "a", "甲");
        let first = drives.attach(&place).repo_id;
        let steps: [&dyn Fn(); 2] = [
            &|| {
                edit_metadata(&place, |metadata| {
                    metadata["createdAt"] = serde_json::json!(created_at)
                })
            },
            &|| date_database(&place, created_at),
        ];
        let [one, two] = if file_first { [0, 1] } else { [1, 0] };
        steps[one]();
        for _ in 0..2 {
            // 只到了一半，分不出是不是补写的。
            assert_eq!(drives.listed()[0].0, first);
        }
        steps[two]();
        let now = drives.listed();
        assert_eq!(now.len(), 1);
        assert_ne!(now[0].0, first, "{created_at} {file_first}");
    }
}

/// 以前接回到一半留下的两份登记，启动时只留有效的那份。
#[test]
fn duplicated_entries_are_settled_at_startup() {
    for displaced_is_valid in [false, true] {
        let drives = Drives::new("replaced-duplicates");
        let place = drives.library("库", "a", "甲");
        let first = drives.attach(&place).repo_id;
        let registry = Connection::open(&drives.state.registry_path).unwrap();
        registry
            .execute_batch(
                "INSERT INTO displaced_repositories (repo_id, name, path, backend_plugin_id,
                   backend_config_json, status, created_at, updated_at, library_id,
                   library_created_at, library_db_created_at, library_volume)
                 SELECT repo_id, name, path, backend_plugin_id, backend_config_json, status,
                   created_at, updated_at, library_id, library_created_at, library_db_created_at,
                   library_volume
                 FROM repositories",
            )
            .unwrap();
        let stale = match displaced_is_valid {
            true => "repositories",
            false => "displaced_repositories",
        };
        let gone = drives.root.join("没有了").to_string_lossy().to_string();
        registry
            .execute(&format!("UPDATE {stale} SET path = ?1"), [&gone])
            .unwrap();
        let restarted = RepositoryState::from_root(drives.state.root.clone());
        let listed = restarted.list_repositories().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(
            (&listed[0].repo_id, Path::new(&listed[0].path)),
            (&first, place.as_path())
        );
        assert_eq!(drives.displaced(), 0);
    }
}

/// 打开时先读上次的内容，不先同步：位置上换成了别的、或者整个不在了，都读不出来，不会把别的资源库的内容当成它的。
#[test]
fn the_last_contents_are_only_read_from_the_same_library() {
    for other_id in ["b", "a"] {
        let drives = Drives::new("replaced-contents");
        let place = drives.library("库", "a", "甲");
        let mine = drives.attach(&place);
        let request = SyncRequest {
            repo_id: mine.repo_id.clone(),
        };
        drives.state.sync_repository(request).unwrap();
        let listed = drives.state.list_repositories().unwrap();
        assert!(listed[0].synced);
        let aside = drives.root.join("收起");
        let newcomer = drives.library("新来的", other_id, "乙乙乙");
        swap(&place, &aside, &newcomer);
        let contents = drives.state.load_snapshot(&mine.repo_id);
        assert!(contents.is_err(), "换成了 {other_id}：{contents:?}");

        fs::rename(&place, &newcomer).unwrap();
        let listed = drives.state.list_repositories().unwrap();
        let gone = listed.iter().find(|one| one.repo_id == mine.repo_id);
        assert!(gone.is_none_or(|one| one.status == "missing" && !one.synced));
        assert!(drives.state.load_snapshot(&mine.repo_id).is_err());
        assert!(!place.exists(), "读不到时不建空的");
    }
}
