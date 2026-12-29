//! Test-only hooks and fixtures for repository backend seams and split-out tests.

#[cfg(test)]
use super::*;
#[cfg(test)]
use std::{
    io::{Read, Write},
    net::TcpListener,
    path::Path,
    sync::{Mutex, MutexGuard, OnceLock},
    thread,
    time::SystemTime,
};

#[cfg(test)]
type TestDownloaderPlaybackHook = fn(serde_json::Value) -> Result<serde_json::Value, String>;
#[cfg(test)]
type TestDownloaderTrackPackageHook = fn(serde_json::Value) -> Result<serde_json::Value, String>;
#[cfg(test)]
type TestBackendStatEntryHook =
    fn(&RepositoryRecord, &Path, &str) -> Option<Result<FileSystemEntry, String>>;

#[cfg(test)]
static TEST_DOWNLOADER_PLAYBACK_HOOK: OnceLock<Mutex<Option<TestDownloaderPlaybackHook>>> =
    OnceLock::new();
#[cfg(test)]
static TEST_DOWNLOADER_TRACK_PACKAGE_HOOK: OnceLock<Mutex<Option<TestDownloaderTrackPackageHook>>> =
    OnceLock::new();
#[cfg(test)]
static TEST_BACKEND_STAT_ENTRY_HOOK: OnceLock<Mutex<Option<TestBackendStatEntryHook>>> =
    OnceLock::new();
#[cfg(test)]
static PLAYBACK_TEST_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

#[cfg(test)]
pub(crate) fn downloader_playback_hook() -> Result<Option<TestDownloaderPlaybackHook>, String> {
    TEST_DOWNLOADER_PLAYBACK_HOOK
        .get_or_init(|| Mutex::new(None))
        .lock()
        .map(|guard| guard.as_ref().copied())
        .map_err(|_| "test downloader playback hook lock poisoned".to_string())
}

#[cfg(test)]
pub(crate) fn downloader_track_package_hook(
) -> Result<Option<TestDownloaderTrackPackageHook>, String> {
    TEST_DOWNLOADER_TRACK_PACKAGE_HOOK
        .get_or_init(|| Mutex::new(None))
        .lock()
        .map(|guard| guard.as_ref().copied())
        .map_err(|_| "test downloader track package hook lock poisoned".to_string())
}

#[cfg(test)]
pub(super) fn backend_stat_entry_hook(
    repo: &RepositoryRecord,
    repo_root: &Path,
    entry_path: &str,
) -> Result<Option<Result<FileSystemEntry, String>>, String> {
    TEST_BACKEND_STAT_ENTRY_HOOK
        .get_or_init(|| Mutex::new(None))
        .lock()
        .map(|guard| {
            guard
                .as_ref()
                .and_then(|hook| hook(repo, repo_root, entry_path))
        })
        .map_err(|_| "test backend stat entry hook lock poisoned".to_string())
}

#[cfg(test)]
pub(crate) fn set_test_downloader_playback_hook(hook: Option<TestDownloaderPlaybackHook>) {
    *TEST_DOWNLOADER_PLAYBACK_HOOK
        .get_or_init(|| Mutex::new(None))
        .lock()
        .expect("test downloader playback hook lock should succeed") = hook;
}

#[cfg(test)]
pub(crate) fn set_test_downloader_track_package_hook(hook: Option<TestDownloaderTrackPackageHook>) {
    *TEST_DOWNLOADER_TRACK_PACKAGE_HOOK
        .get_or_init(|| Mutex::new(None))
        .lock()
        .expect("test downloader track package hook lock should succeed") = hook;
}

#[cfg(test)]
pub(super) fn set_test_backend_stat_entry_hook(hook: Option<TestBackendStatEntryHook>) {
    *TEST_BACKEND_STAT_ENTRY_HOOK
        .get_or_init(|| Mutex::new(None))
        .lock()
        .expect("test backend stat entry hook lock should succeed") = hook;
}

#[cfg(test)]
thread_local! {
    static TEST_PAGE_LIMIT: std::cell::Cell<Option<i64>> = const { std::cell::Cell::new(None) };
}

/// 模拟磁盘满：这个线程以后打开的资源库数据库最多只能有这么多页，再写就报 `DiskFull`。
#[cfg(test)]
pub(super) fn set_test_page_limit(limit: Option<i64>) {
    TEST_PAGE_LIMIT.set(limit);
}

#[cfg(test)]
pub(super) fn apply_test_page_limit(connection: &Connection) -> Result<(), rusqlite::Error> {
    match TEST_PAGE_LIMIT.get() {
        // 上限小于现有页数时，SQLite 会取现有页数。
        Some(limit) => connection.execute_batch(&format!("PRAGMA max_page_count = {limit};")),
        None => Ok(()),
    }
}

/// 串行化改进程级测试状态的用例：上面三个 hook 和 `MOMOBKO_TEST_EXPECTED_REPO_ID` 环境变量。
/// 全 crate 共用这一把锁，测试模块各起一把就拦不住并行测试互相覆盖 hook。
#[cfg(test)]
pub(crate) fn playback_test_lock() -> MutexGuard<'static, ()> {
    PLAYBACK_TEST_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .expect("playback test lock should succeed")
}

#[cfg(test)]
pub(crate) fn create_test_state(label: &str) -> (RepositoryState, PathBuf, PathBuf, PathBuf) {
    let root = unique_temp_dir(label);
    let repo_root = root.join("repo");
    fs::create_dir_all(&repo_root).expect("repo root should be created");
    let root = canonicalize_local_path(&root).expect("test root should canonicalize");
    let repo_root = canonicalize_local_path(&repo_root).expect("repo root should canonicalize");
    let state_root = root.join("state");
    let thumbnail_root = repo_root.join(REPO_META_DIR).join("thumbnails");
    (
        RepositoryState::from_root(state_root),
        root,
        repo_root,
        thumbnail_root,
    )
}

#[cfg(test)]
pub(crate) fn create_repository_without_initial_sync(
    state: &RepositoryState,
    repo_root: &Path,
) -> String {
    let repo_id = format!(
        "repo-{}",
        slugify_repo_id("test", &repo_root.to_string_lossy())
    );
    let library_id = fixture_library_id(&repo_id);
    state
        .ensure_initialized()
        .expect("repository state should initialize");
    install_local_filesystem_test_plugin_archive(&state.root);
    let repo_path = repo_root.to_string_lossy().to_string();
    let backend = RepositoryBackendRecord {
        plugin_id: LOCAL_FILESYSTEM_PLUGIN_ID.to_string(),
        config: serde_json::json!({}),
    };
    let seed = RepositorySeed {
        repo_id: &repo_id,
        library_id: &library_id,
        name: "Test Repo",
        root_path: "",
        status: "ready",
    };
    initialize_repository_directory(&state.root, repo_root, &seed, &backend)
        .expect("repository files should be prepared");
    let registry = Connection::open(&state.registry_path).expect("registry should open");
    registry
        .execute(
            r#"
            INSERT OR REPLACE INTO repositories (
              repo_id, name, path, backend_plugin_id, backend_config_json, status, created_at,
              updated_at, library_id
            )
            VALUES (?1, ?2, ?3, ?4, ?5, 'ready', ?6, ?6, ?7)
            "#,
            params![
                &repo_id,
                "Test Repo",
                &repo_path,
                LOCAL_FILESYSTEM_PLUGIN_ID,
                "{}",
                now_rfc3339(),
                library_id
            ],
        )
        .expect("repository should be registered");
    repo_id
}

#[cfg(test)]
pub(crate) fn create_local_repository_record_for_external_tests(
    state: &RepositoryState,
    repo_root: &Path,
) -> String {
    let repo_id = format!(
        "repo-{}",
        slugify_repo_id("external", &repo_root.to_string_lossy())
    );
    let library_id = fixture_library_id(&repo_id);
    state
        .ensure_initialized()
        .expect("repository state should initialize");
    let runtime_plugin_root = plugin::runtime_plugins_dir(&state.root);
    write_test_plugin_archive_with_manifest(
        &runtime_plugin_root.join("local-filesystem.momoplug"),
        test_plugin_manifest_json(
            LOCAL_FILESYSTEM_PLUGIN_ID,
            "Local Filesystem",
            serde_json::json!({
                "kind": "filesystem",
                "category": "source",
                "type": {
                    "layer": "source",
                    "kind": "filesystem"
                },
                "capabilities": ["browse", "read", "write", "watch", "sync", "localRootPath"],
                "permissions": ["filesystem:read", "filesystem:write"],
                "runtime": "manifest-only",
                "source": "system",
                "contributes": {
                    "settings": {
                        "schemaVersion": 1,
                        "settingsPage": {
                            "label": "本地文件系统",
                            "description": "配置本地资源库的文件检索方式。",
                            "order": 10
                        },
                        "fields": [
                            {
                                "key": "fileSearchMode",
                                "label": "文件检索方式",
                                "type": "select",
                                "description": "NTFS 与 Everything 不可用时会自动回退到现有扫描。",
                                "default": "recursive",
                                "options": [
                                    { "label": "现有扫描", "value": "recursive" },
                                    { "label": "NTFS 索引", "value": "ntfs" },
                                    { "label": "Everything 索引", "value": "everything" }
                                ]
                            }
                        ]
                    }
                }
            }),
        ),
    );
    let metadata_dir = repo_root.join(REPO_META_DIR);
    fs::create_dir_all(&metadata_dir).expect("metadata dir should be created");
    let now = now_rfc3339();
    let metadata = RepositoryMetadataFile {
        repo_id: library_id.clone(),
        name: "External Test Repo".to_string(),
        root_path: repo_root.to_string_lossy().to_string(),
        backend_plugin_id: LOCAL_FILESYSTEM_PLUGIN_ID.to_string(),
        backend_config: serde_json::json!({}),
        created_at: Some(now.clone()),
        schema_version: REPO_SCHEMA_VERSION,
    };
    fs::write(
        metadata_dir.join(REPO_METADATA_FILE_NAME),
        serde_json::to_string_pretty(&metadata).expect("metadata should encode"),
    )
    .expect("metadata should be written");
    let connection =
        Connection::open(metadata_dir.join(REPO_DB_FILE_NAME)).expect("repository db should open");
    ensure_repository_schema_current(&connection).expect("repository schema should initialize");
    seed_repository_data(
        &connection,
        &RepositorySeed {
            repo_id: &repo_id,
            library_id: &library_id,
            name: "External Test Repo",
            root_path: "",
            status: "ready",
        },
        &now,
    )
    .expect("repository data should seed");

    let registry = Connection::open(&state.registry_path).expect("registry should open");
    registry
        .execute(
            r#"
            INSERT OR REPLACE INTO repositories (
              repo_id, name, path, backend_plugin_id, backend_config_json, status, created_at,
              updated_at, library_id
            )
            VALUES (?1, ?2, ?3, ?4, ?5, 'ready', ?6, ?6, ?7)
            "#,
            params![
                &repo_id,
                "External Test Repo",
                repo_root.to_string_lossy().to_string(),
                LOCAL_FILESYSTEM_PLUGIN_ID,
                "{}",
                now,
                library_id
            ],
        )
        .expect("repository should be registered");
    repo_id
}

/// 只写一条资源库登记，不准备 `.momo` 存储也不检查后端插件，模拟插件被移除或 `.momo` 被删后留下的登记。
#[cfg(test)]
pub(crate) fn register_repository_record_only(
    state: &RepositoryState,
    repo_id: &str,
    repo_root: &Path,
    backend_plugin_id: &str,
) {
    state
        .ensure_initialized()
        .expect("repository state should initialize");
    let registry = Connection::open(&state.registry_path).expect("registry should open");
    registry
        .execute(
            r#"
            INSERT INTO repositories (
              repo_id, name, path, backend_plugin_id, backend_config_json, status, created_at, updated_at,
              library_volume
            )
            VALUES (?1, ?2, ?3, ?4, '{}', 'ready', ?5, ?5, ?6)
            "#,
            params![
                repo_id,
                "Orphaned Backend Repo",
                repo_root.to_string_lossy().to_string(),
                backend_plugin_id,
                now_rfc3339(),
                place_on_volume(repo_root).0
            ],
        )
        .expect("repository should be registered");
}

/// 装一个素材类型插件，`library_kind` 是它的 `contributes.libraryKind`。
#[cfg(test)]
pub(crate) fn install_library_kind_plugin(
    state: &RepositoryState,
    plugin_id: &str,
    library_kind: serde_json::Value,
) {
    write_test_plugin_archive_with_manifest(
        &plugin::runtime_plugins_dir(&state.root).join(format!("{plugin_id}.momoplug")),
        test_plugin_manifest_json(
            plugin_id,
            "Library Kind",
            serde_json::json!({
                "kind": "library-kind",
                "category": "library-kind",
                "contributes": { "libraryKind": library_kind }
            }),
        ),
    );
}

/// 装一个只有声明的插件，`contributes` 照写进清单。
#[cfg(test)]
pub(crate) fn install_contributing_plugin(
    state: &RepositoryState,
    plugin_id: &str,
    contributes: serde_json::Value,
) {
    write_test_plugin_archive_with_manifest(
        &plugin::runtime_plugins_dir(&state.root).join(format!("{plugin_id}.momoplug")),
        test_plugin_manifest_json(
            plugin_id,
            "Contributing",
            serde_json::json!({
                "kind": "parser", "category": "parser", "contributes": contributes
            }),
        ),
    );
}

/// 装一个清单上就绪的本地根目录来源插件。测试里没有 Host 接它的调用，所以对它的后端调用都会失败。
#[cfg(test)]
pub(crate) fn install_unreachable_filesystem_source_plugin(
    state: &RepositoryState,
    plugin_id: &str,
) {
    write_test_plugin_archive_with_manifest(
        &plugin::runtime_plugins_dir(&state.root).join(format!("{plugin_id}.momoplug")),
        test_plugin_manifest_json(
            plugin_id,
            "Unreachable Filesystem",
            serde_json::json!({
                "kind": "filesystem",
                "category": "source",
                "type": {
                    "layer": "source",
                    "kind": "filesystem"
                },
                "capabilities": ["browse", "read", "write", "watch", "sync", "localRootPath"],
                "permissions": ["filesystem:read", "filesystem:write"],
                "runtime": "manifest-only"
            }),
        ),
    );
}

#[cfg(test)]
pub(crate) fn serve_test_http_body(body: impl AsRef<[u8]> + Send + 'static) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("test HTTP server should bind");
    let addr = listener
        .local_addr()
        .expect("test HTTP server address should resolve");
    thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut request = [0_u8; 1024];
            let _ = stream.read(&mut request);
            let body = body.as_ref();
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.write_all(body);
        }
    });
    format!("http://{addr}/asset.txt")
}

#[cfg(test)]
pub(crate) fn unique_temp_dir(label: &str) -> PathBuf {
    let unique = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .expect("system time should be after unix epoch")
        .as_nanos();
    std::env::temp_dir().join(format!("momobako-{label}-{}-{unique}", std::process::id()))
}

#[cfg(test)]
fn test_plugin_manifest_json(
    plugin_id: &str,
    name: &str,
    overrides: serde_json::Value,
) -> serde_json::Value {
    let mut manifest = serde_json::json!({
        "pluginId": plugin_id,
        "legacyPluginIds": [],
        "name": name,
        "version": "0.1.0",
        "kind": "metadata",
        "description": "Test plugin.",
        "capabilities": ["metadata"],
        "enabled": true,
        "sdk": "backend",
        "entry": {},
        "source": "user",
        "runtime": "manifest-only",
        "permissions": [],
        "compat": {
            "sdkVersion": "1",
            "legacyPluginIds": []
        },
        "status": "ready"
    });
    if let (Some(target), Some(extra_fields)) = (manifest.as_object_mut(), overrides.as_object()) {
        for (key, value) in extra_fields {
            target.insert(key.clone(), value.clone());
        }
    }
    manifest
}

#[cfg(test)]
fn write_test_plugin_archive_with_manifest(path: &Path, manifest: serde_json::Value) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("plugin archive parent should be created");
    }
    let plugin_id = manifest
        .get("pluginId")
        .and_then(|value| value.as_str())
        .unwrap_or("user.sample-metadata");
    let file = File::create(path).expect("plugin archive should be created");
    let mut archive = zip::ZipWriter::new(file);
    let root_dir = format!("{plugin_id}-0.1.0");
    archive
        .start_file(
            format!("{root_dir}/manifest.json"),
            zip::write::SimpleFileOptions::default(),
        )
        .expect("plugin manifest entry should be created");
    archive
        .write_all(
            serde_json::to_vec_pretty(&manifest)
                .expect("plugin manifest should encode")
                .as_slice(),
        )
        .expect("plugin manifest should write");
    archive.finish().expect("plugin archive should finish");
}

#[cfg(test)]
pub(crate) fn insert_virtual_asset(
    state: &RepositoryState,
    repo_id: &str,
    path: &str,
    filename: &str,
    provider_item_id: &str,
    source_payload: serde_json::Value,
) {
    let library = library_of(state, repo_id);
    let connection = Connection::open(
        Path::new(&path_from_repo(state, repo_id))
            .join(REPO_META_DIR)
            .join(REPO_DB_FILE_NAME),
    )
    .expect("repository db should open");
    connection
        .execute(
            r#"
            INSERT INTO assets (
              asset_id, repo_id, path, filename, extension, size_bytes, created_at, modified_at,
              hash, status, version, updated_at, thumbnail_path, is_virtual, provider_id,
              provider_item_id, source_payload_json, local_absolute_path
            )
            VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6, ?6, NULL, 'synced', 1, ?6, NULL, 1, ?7, ?8, ?9, NULL)
            "#,
            params![
                asset_id_for_path(&library, path),
                library,
                path,
                filename,
                "mp3",
                "2026-06-14T00:00:00Z",
                "netease-cloud-music",
                provider_item_id,
                source_payload.to_string(),
            ],
        )
        .expect("virtual asset should be inserted");
}

#[cfg(test)]
pub(crate) fn insert_asset_metadata_number(
    state: &RepositoryState,
    repo_id: &str,
    path: &str,
    key: &str,
    value_json: &str,
) {
    let library = library_of(state, repo_id);
    let connection = Connection::open(
        Path::new(&path_from_repo(state, repo_id))
            .join(REPO_META_DIR)
            .join(REPO_DB_FILE_NAME),
    )
    .expect("repository db should open");
    connection
        .execute(
            r#"
            INSERT INTO metadata (
              asset_id, key, value_type, value_json, version, updated_at
            )
            VALUES (?1, ?2, 'number', ?3, 1, ?4)
            "#,
            params![
                asset_id_for_path(&library, path),
                key,
                value_json,
                "2026-06-14T00:00:00Z"
            ],
        )
        .expect("metadata should be inserted");
}

#[cfg(test)]
pub(crate) fn update_repository_backend_config(
    state: &RepositoryState,
    repo_id: &str,
    backend_config: serde_json::Value,
) {
    let registry = Connection::open(&state.registry_path).expect("registry should open");
    registry
        .execute(
            "UPDATE repositories SET backend_config_json = ?2 WHERE repo_id = ?1",
            params![repo_id, backend_config.to_string()],
        )
        .expect("repository backend config should update");
}

#[cfg(test)]
fn path_from_repo(state: &RepositoryState, repo_id: &str) -> String {
    let registry = Connection::open(&state.registry_path).expect("registry should open");
    registry
        .query_row(
            "SELECT path FROM repositories WHERE repo_id = ?1",
            [repo_id],
            |row| row.get::<_, String>(0),
        )
        .expect("repository path should load")
}

/// 测试建的资源库在文件夹里写的编号。故意和本机编号不一样，哪里用错了整套测试都会露出来。
#[cfg(test)]
pub(super) fn fixture_library_id(repo_id: &str) -> LibraryId {
    LibraryId::written(format!("library-of-{repo_id}"))
}

/// 登记着的资源库读写数据库用的两个编号。
#[cfg(test)]
pub(super) fn library_of(state: &RepositoryState, repo_id: &str) -> LibraryKey {
    let record = state.load_repository_record(repo_id);
    record.expect("repository record should load").library
}

/// 素材编号由资源库和路径算出，别的模块的测试用它直接指定测试建的资源库里的素材。
#[cfg(test)]
pub(crate) fn test_asset_id(repo_id: &str, path: &str) -> String {
    let library = LibraryKey::new(fixture_library_id(repo_id), repo_id);
    asset_id_for_path(&library, path)
}

/// 整理计划里模拟断电的位置，和还要经过几次才断。
#[cfg(test)]
type OperationCrash = Option<(&'static str, usize)>;

#[cfg(test)]
thread_local! {
    static OPERATION_CRASH: std::cell::Cell<OperationCrash> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
thread_local! {
    static TRASHED_PLACES_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// 为分清旧记录读了一遍回收站清单和文件夹编号。
#[cfg(test)]
pub(super) fn note_trashed_places_read() {
    TRASHED_PLACES_READS.with(|reads| reads.set(reads.get() + 1));
}

/// 这个线程从上次问起读了几遍。
#[cfg(test)]
pub(crate) fn take_trashed_places_reads() -> usize {
    TRASHED_PLACES_READS.with(std::cell::Cell::take)
}

/// 下一次移完、还没记进库时要插进来做的事。
#[cfg(test)]
type OperationInterruption = Option<Box<dyn FnOnce()>>;

#[cfg(test)]
thread_local! {
    static OPERATION_INTERRUPTION: std::cell::RefCell<OperationInterruption> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(crate) fn interrupt_operation(interruption: impl FnOnce() + 'static) {
    OPERATION_INTERRUPTION.with(|cell| *cell.borrow_mut() = Some(Box::new(interruption)));
}

/// 让操作在第 `after + 1` 次走到 `point` 时 panic，相当于进程当场没了。
#[cfg(test)]
pub(crate) fn set_operation_crash(crash: OperationCrash) {
    OPERATION_CRASH.with(|cell| cell.set(crash));
}

#[cfg(test)]
pub(super) fn operation_crash_point(point: &str) {
    if point == "moved" {
        if let Some(interruption) = OPERATION_INTERRUPTION.with(|cell| cell.borrow_mut().take()) {
            interruption();
        }
    }
    OPERATION_CRASH.with(|cell| match cell.get() {
        Some((wanted, 0)) if wanted == point => {
            cell.set(None);
            panic!("模拟操作中断：{point}");
        }
        Some((wanted, left)) if wanted == point => cell.set(Some((wanted, left - 1))),
        _ => {}
    });
}

/// 测试里直接改一项元数据，不留修订。
#[cfg(test)]
pub(super) fn put_test_metadata(
    connection: &Connection,
    asset_id: &str,
    key: &str,
    value: &serde_json::Value,
) -> Result<(), rusqlite::Error> {
    asset_store::put_metadata(connection, asset_id, key, value, &now_rfc3339())
}

#[cfg(test)]
type GatherHook = Option<Box<dyn FnMut(&Path)>>;

#[cfg(test)]
thread_local! {
    static GATHER_TAKEN: std::cell::RefCell<GatherHook> = const { std::cell::RefCell::new(None) };
    static GATHER_PLACING: std::cell::RefCell<GatherHook> = const { std::cell::RefCell::new(None) };
    static GATHER_SPACE: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

/// 每取完一个来源文件、还没核对它变没变时做一下，模拟用户正在改它。
#[cfg(test)]
pub(super) fn set_gather_taken(hook: GatherHook) {
    GATHER_TAKEN.with(|cell| *cell.borrow_mut() = hook);
}

#[cfg(test)]
pub(super) fn gather_taken(source: &Path) {
    GATHER_TAKEN.with(|cell| {
        if let Some(hook) = cell.borrow_mut().as_mut() {
            hook(source);
        }
    });
}

/// 名字定好了、还没放过去时做一下，模拟别的程序刚好放了同名的。
#[cfg(test)]
pub(super) fn set_gather_placing(hook: GatherHook) {
    GATHER_PLACING.with(|cell| *cell.borrow_mut() = hook);
}

#[cfg(test)]
pub(super) fn gather_placing(target: &Path) {
    GATHER_PLACING.with(|cell| {
        if let Some(hook) = cell.borrow_mut().as_mut() {
            hook(target);
        }
    });
}

#[cfg(test)]
thread_local! {
    static FILES_HASHED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// 又从头读了一个文件算哈希。
#[cfg(test)]
pub(super) fn note_file_hashed() {
    FILES_HASHED.set(FILES_HASHED.get() + 1);
}

/// 收的时候拿着写锁不能再从头读文件，读了就报错。
#[cfg(test)]
pub(crate) fn locked_without_hashing(
    work: &mut dyn FnMut() -> Result<(), String>,
) -> Result<(), String> {
    let before = FILES_HASHED.get();
    work()?;
    match FILES_HASHED.get() - before {
        0 => Ok(()),
        count => Err(format!("拿着写锁又读了 {count} 个文件")),
    }
}

#[cfg(test)]
thread_local! {
    static TEST_DISKS: std::cell::RefCell<Vec<(PathBuf, &'static str)>> = const { std::cell::RefCell::new(Vec::new()) };
    static OTHER_VOLUME: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
    static RENAME_ASIDE_REPORTS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static PUT_BACK_FAILS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static BUSY: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

/// 列表里这个资源库是哪一个，删除时带上的。
#[cfg(test)]
pub(super) fn library_stamp(state: &RepositoryState, repo_id: &str) -> Option<LibraryStamp> {
    let record = state.load_repository_record(repo_id);
    record.ok().and_then(|record| record.summary.library)
}

/// 现在插着的盘：挂在哪个文件夹、标识是什么，标识空着是认不出的盘。没挂在它们下面的都在一块固定的盘上。
#[cfg(test)]
pub(super) fn set_test_disks(disks: &[(&Path, &'static str)]) {
    let disks = disks
        .iter()
        .map(|(root, id)| (canonicalize_local_path(root).unwrap(), *id));
    TEST_DISKS.with(|cell| *cell.borrow_mut() = disks.collect());
}

/// 测试里不问系统，不然认不认得出要看在什么盘上跑。
#[cfg(test)]
pub(super) fn test_volume(folder: &Path) -> Option<Volume> {
    let folder = canonicalize_local_path(folder).ok()?;
    let disks = TEST_DISKS.with(|cell| cell.borrow().clone());
    let disk = disks.into_iter().find(|(root, _)| folder.starts_with(root));
    let root = folder.ancestors().last().unwrap_or(&folder).to_path_buf();
    let (root, id) = disk.unwrap_or((root, "fixed"));
    let id = id.to_string();
    (!id.is_empty()).then_some(Volume { id, root })
}

/// 这个文件夹当成另一个挂载点：盘号不同，也看不出它通到哪。
#[cfg(test)]
pub(super) fn set_other_volume(folder: Option<PathBuf>) {
    OTHER_VOLUME.with(|cell| *cell.borrow_mut() = folder);
}

#[cfg(test)]
pub(super) fn is_on_other_volume(path: &Path) -> bool {
    OTHER_VOLUME.with(|cell| {
        let folder = cell.borrow();
        folder
            .as_ref()
            .is_some_and(|folder| path.starts_with(folder))
    })
}

/// 原文件改成了临时名字，系统却说没成。
#[cfg(test)]
pub(super) fn set_rename_aside_reports(fails: bool) {
    RENAME_ASIDE_REPORTS.set(fails);
}

#[cfg(test)]
pub(super) fn renamed_aside() -> std::io::Result<()> {
    match RENAME_ASIDE_REPORTS.get() {
        true => Err(std::io::ErrorKind::TimedOut.into()),
        false => Ok(()),
    }
}

/// 没移走的原文件改不回原来的名字。
#[cfg(test)]
pub(super) fn set_put_back_fails(fails: bool) {
    PUT_BACK_FAILS.set(fails);
}

#[cfg(test)]
pub(super) fn putting_back() -> std::io::Result<()> {
    match PUT_BACK_FAILS.get() {
        true => Err(std::io::ErrorKind::PermissionDenied.into()),
        false => Ok(()),
    }
}

/// 别的程序一直开着这个文件写。
#[cfg(test)]
pub(super) fn set_busy(path: Option<PathBuf>) {
    BUSY.with(|cell| *cell.borrow_mut() = path);
}

#[cfg(test)]
pub(super) fn is_busy(path: &Path) -> bool {
    BUSY.with(|cell| cell.borrow().as_deref() == Some(path))
}

/// 暂存最多还能写多少字节，模拟磁盘满。
#[cfg(test)]
pub(super) fn set_gather_space(bytes: Option<u64>) {
    GATHER_SPACE.set(bytes);
}

#[cfg(test)]
pub(super) fn gather_space(bytes: u64) -> std::io::Result<()> {
    let Some(left) = GATHER_SPACE.get() else {
        return Ok(());
    };
    let left = left
        .checked_sub(bytes)
        .ok_or(std::io::ErrorKind::StorageFull)?;
    GATHER_SPACE.set(Some(left));
    Ok(())
}

/// 不经过任务直接收：不取消，不报进度，也没有别人抢写锁。
#[cfg(test)]
pub(crate) fn gather_on(state: &RepositoryState) -> Gather<'_> {
    Gather {
        state,
        cancellation: &NeverCancelled,
        report: &|_| {},
        locked: &|work| work(),
    }
}

/// 一直放行的收集请求；`before_import` 在入库前跑一次，模仿下载期间发生的事。
#[cfg(test)]
pub(crate) struct OpenGate<F: Fn() = fn()> {
    pub(crate) before_import: F,
}

#[cfg(test)]
impl OpenGate {
    pub(crate) fn new() -> Self {
        Self {
            before_import: || {},
        }
    }
}

#[cfg(test)]
impl<F: Fn() + Sync> crate::services::repository::ExternalGate for OpenGate<F> {
    type Permit = ();

    fn collector(&self) -> crate::services::repository::ExternalCollector {
        crate::services::repository::ExternalCollector {
            app: "Test".to_string(),
            browser_extension: true,
        }
    }

    fn wanted(&self) -> Result<(), crate::services::repository::ExternalRequestError> {
        Ok(())
    }

    fn admit(&self) -> Result<(), crate::services::repository::ExternalRequestError> {
        (self.before_import)();
        Ok(())
    }
}
