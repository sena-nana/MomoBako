//! 大资源库验收：列表大到一次收发装不下时，用真的插件包和插件宿主同步，途中有人改文件、插件重新加载也要对得上。
//!
//! ```text
//! yarn plugins:build:dev && yarn plugins:package
//! cargo test -p momobako-nana --lib paged_library -- --ignored --nocapture
//! ```
//!
//! 会改当前目录、装上进程里唯一的插件宿主，只能单独跑，平时跳过。环境变量：`MOMOBAKO_PAGED_FILES` 本机资源库
//! 放多少个文件（默认 70000，超过线协议一个列表的 65536 项），`MOMOBAKO_PAGED_DEPTH` 最深的文件夹有几层（默认
//! 40，整份交回最多三十来层），`MOMOBAKO_PAGED_FIRST` 建库时先放多少个（默认 20000，余下的后加），
//! `MOMOBAKO_PAGED_EAGLE` Eagle 库放多少件（默认 20000，0 是不测）。

use std::{
    fs,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use serde_json::{Value, json};

use crate::backend::services::{
    mutsuki_host,
    mutsuki_runner::{RepositoryCreate, RepositorySync},
    repository::{
        EntryQuery, FileBrowserRequest, FileBrowserSnapshot, RepositoryMutationRequest,
        SmartFolderMutationRequest, SyncRequest, SyncResult,
    },
};
use crate::services::NativeServices;

const LOCAL: &str = "momobako.local-filesystem";
const EAGLE: &str = "momobako.source.eagle-library";

fn setting(name: &str, default: usize) -> usize {
    let value = std::env::var(name).ok();
    value.map_or(default, |value| value.parse().expect("是个数"))
}

struct Bench {
    services: NativeServices,
}

impl Bench {
    fn create(&self, repo_id: &str, folder: &Path, plugin: Option<&str>) {
        let request = RepositoryMutationRequest {
            repo_id: Some(repo_id.into()),
            name: repo_id.into(),
            path: folder.to_string_lossy().into_owned(),
            backend_plugin_id: plugin.map(str::to_string),
            backend_config: None,
            skip_initial_sync: false,
        };
        let at = Instant::now();
        let made = self.services.tasks.run::<RepositoryCreate>(request);
        made.expect("建资源库");
        println!("{repo_id} 建好并首次同步 {:?}", at.elapsed());
    }

    fn sync(&self, repo_id: &str, label: &str) -> SyncResult {
        let request = SyncRequest {
            repo_id: repo_id.into(),
        };
        let at = Instant::now();
        let run = self.services.tasks.run::<RepositorySync>(request);
        let result = run.expect("同步").result;
        println!("{repo_id} {label} {:?} {result:?}", at.elapsed());
        result
    }

    fn browse(&self, repo_id: &str, folder: &str, special: Option<&str>) -> FileBrowserSnapshot {
        let request = FileBrowserRequest {
            repo_id: repo_id.into(),
            directory_path: Some(folder.into()),
            include_tree: Some(special.is_none()),
            special_location: special.map(str::to_string),
            offset: Some(0),
            limit: Some(200),
            sort: None,
        };
        let at = Instant::now();
        let page = self.services.file_browser.get_file_browser(request);
        println!("{repo_id} 打开「{folder}」第一屏 {:?}", at.elapsed());
        page.expect("读目录")
    }
}

/// 文件夹里一共多少个文件，宿主自己的不算。
fn on_disk(folder: &Path) -> i64 {
    let entries = fs::read_dir(folder).expect("读文件夹").flatten();
    let count = entries.map(|entry| {
        let path = entry.path();
        if entry.file_name() == ".momo" {
            0
        } else if path.is_dir() {
            on_disk(&path)
        } else {
            1
        }
    });
    count.sum()
}

/// 每个文件夹 1000 个文件。
fn write_files(folder: &Path, range: std::ops::Range<usize>) {
    for at in range {
        let place = folder.join(format!("第 {} 组", at / 1000));
        if at % 1000 == 0 {
            fs::create_dir_all(&place).expect("文件夹");
        }
        fs::write(place.join(format!("{at:06}.dat")), format!("内容 {at}")).expect("写文件");
    }
}

#[test]
#[ignore = "要先打好插件包，见文件注释"]
fn libraries_too_big_for_one_answer_still_sync() {
    let packages = Path::new(env!("CARGO_MANIFEST_DIR")).join("../External/Plugins/.packages");
    let root = std::env::temp_dir().join(format!("momobako-paged-{}", std::process::id()));
    let plugins = root.join(".service-data/plugins/builtin");
    fs::create_dir_all(&plugins).expect("插件目录");
    for package in fs::read_dir(&packages).expect("先打好插件包").flatten() {
        let name = package.file_name().to_string_lossy().into_owned();
        if name.starts_with("local-filesystem") || name.starts_with("source-eagle") {
            fs::copy(package.path(), plugins.join(&name)).expect("放插件包");
        }
    }
    std::env::set_current_dir(&root).expect("服务目录落在临时目录");
    let services = NativeServices::start().expect("启动服务");
    let bench = Bench { services };
    local(&bench, &root.join("本机"));
    let eagle = setting("MOMOBAKO_PAGED_EAGLE", 20_000);
    if eagle > 0 {
        eagle_library(&bench, &root.join("大.library"), eagle);
    }
    drop(bench);
    let _ = fs::remove_dir_all(root);
}

fn local(bench: &Bench, folder: &Path) {
    let files = setting("MOMOBAKO_PAGED_FILES", 70_000);
    let depth = setting("MOMOBAKO_PAGED_DEPTH", 40);
    let deep = (1..=depth)
        .map(|level| format!("层{level}"))
        .collect::<Vec<_>>();
    let deep = deep.join("/");
    fs::create_dir_all(folder.join(&deep)).expect("很深的文件夹");
    fs::write(folder.join(&deep).join("底.dat"), "底").expect("写文件");
    let first = files.min(setting("MOMOBAKO_PAGED_FIRST", 20_000));
    write_files(folder, 0..first);
    bench.create("local", folder, None);
    let result = bench.sync("local", "没变化");
    assert_eq!(result.scanned_files, first as i64 + 1);
    assert!(!result.changed);
    let bottom = bench.browse("local", &deep, None);
    assert_eq!(bottom.entries.len(), 1, "{depth} 层深的也在");

    write_files(folder, first..files);
    let result = bench.sync("local", "加到全部");
    assert_eq!(result.created_assets, (files - first) as i64);
    bench.sync("local", "没变化");
    for at in 0..100 {
        fs::write(folder.join(format!("第 0 组/{at:06}.dat")), "变了内容").expect("改文件");
    }
    let result = bench.sync("local", "变 100 件");
    assert_eq!(result.updated_assets, 100);
    bench.browse("local", "", None);
    let page = bench.browse("local", "第 0 组", None);
    assert_eq!((page.total_entries, page.entries.len()), (1000, 200));

    if files > 20_000 {
        stirred_while_syncing(bench, folder);
    }

    // 旧式请求没有 `page`：装得下的照旧整份交，装不下的说明原因，不是一个空的答复。
    let whole = |method: &str, at: &Path| {
        let payload = json!({ "repoRoot": at, "directoryPath": "" });
        mutsuki_host::call_plugin(LOCAL, method, payload)
    };
    let small = whole("filesystem.listTree", &folder.join("第 0 组"));
    assert_eq!(small, Ok(json!([])));
    let small = whole("filesystem.listFiles", &folder.join("第 0 组")).expect("整份");
    assert_eq!(small.as_array().map(Vec::len), Some(1000));
    if files > 65_536 {
        let error = whole("filesystem.listFiles", folder).expect_err("装不下");
        println!("旧式请求：{error}");
        assert!(
            error.contains("listFiles") && error.contains("没有交出去"),
            "{error}"
        );
    }
}

/// 同步途中有人在改，插件也重新加载。
fn stirred_while_syncing(bench: &Bench, folder: &Path) {
    // 上面加的几万个文件，监听还要收一遍；等它收完，下面的同步才和改动碰在一起。
    std::thread::sleep(Duration::from_secs(5));
    bench.sync("local", "监听收完了");

    // 同步途中一直有人增、删、改名，插件也重新加载两次：这次可以没赶上，但不能失败，再同步一次就和磁盘一样。
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let stirring = scope.spawn(|| {
            let place = folder.join("第 1 组");
            let file = |at: usize| place.join(format!("{:06}.dat", 1000 + at));
            let mut stirred = 0;
            while stirred < 500 && !done.load(Ordering::Acquire) {
                let at = stirred;
                fs::remove_file(file(at)).expect("删");
                fs::rename(file(at + 500), place.join(format!("改名{at}.dat"))).expect("改名");
                fs::write(place.join(format!("新{at}.dat")), format!("新的 {at}")).expect("加");
                if at == 15 || at == 90 {
                    mutsuki_host::reload_plugins().expect("重新加载插件");
                }
                std::thread::sleep(Duration::from_millis(20));
                stirred += 1;
            }
            stirred
        });
        let request = SyncRequest {
            repo_id: "local".into(),
        };
        let run = bench.services.tasks.run::<RepositorySync>(request);
        done.store(true, Ordering::Release);
        let stirred = stirring.join().expect("动完了");
        let result = run.expect("途中有人改也不失败").result;
        println!("local 边同步边有人动了 {stirred} 次 {result:?}");
        assert!(stirred > 90, "两次重新加载都赶在同步途中");
    });
    let result = bench.sync("local", "动完再同步");
    assert_eq!(result.scanned_files, on_disk(folder));
    let result = bench.sync("local", "已经对上了");
    let written = (result.created_assets, result.updated_assets);
    assert_eq!((written, result.deleted_assets), ((0, 0), 0));
}

/// 一个 Eagle 库：每件都有说明，四件里有一件在回收站；标签组多到一次写不下。
fn write_eagle(root: &Path, assets: usize) {
    let folders = (0..20).map(|at| json!({ "id": format!("F{at}"), "name": format!("夹{at}") }));
    let group = |at: usize| {
        let tags = (0..600).map(|tag| format!("第{at}组里名字很长很长很长很长的标签{tag}"));
        json!({ "id": format!("G{at}"), "name": format!("组{at}"), "tags": tags.collect::<Vec<_>>() })
    };
    let metadata = json!({
        "folders": folders.collect::<Vec<_>>(), "smartFolders": [], "quickAccess": [],
        "tagsGroups": (0..100).map(group).collect::<Vec<_>>(),
    });
    fs::create_dir_all(root.join("images")).expect("库");
    fs::write(root.join("metadata.json"), metadata.to_string()).expect("metadata.json");
    for at in 0..assets {
        let info = root.join(format!("images/A{at:06}.info"));
        fs::create_dir_all(&info).expect("素材");
        fs::write(info.join(format!("图{at}.dat")), format!("{at}")).expect("文件");
        let metadata = json!({
            "id": format!("A{at:06}"), "name": format!("图{at}"), "ext": "dat", "size": 1,
            "folders": [format!("F{}", at % 20)], "isDeleted": at % 4 == 0, "tags": ["标签"],
            "btime": 1_700_000_000_000_i64, "modifiedAt": 1_700_000_000_000_i64, "url": "",
            "annotation": format!("第 {at} 件的说明").repeat(5),
        });
        fs::write(info.join("metadata.json"), metadata.to_string()).expect("素材信息");
    }
}

fn eagle_library(bench: &Bench, root: &Path, assets: usize) {
    write_eagle(root, assets);
    bench.create("eagle", root, Some(EAGLE));
    let result = bench.sync("eagle", "没变化");
    assert_eq!(result.scanned_files, assets as i64);
    assert!(!result.changed);
    let trashed = (0..20).map(|at| bench.browse("eagle", &format!("夹{at}"), Some("trash")));
    let trashed = trashed.map(|page| page.total_entries).sum::<usize>();
    assert_eq!(trashed, assets / 4, "回收站里的都在");
    let folder = bench.browse("eagle", "夹1", None);
    assert_eq!(folder.total_entries, assets / 20);

    // 仓库状态大到要分批写：标签组一个不少，新的智能文件夹写进了 Eagle 的文件。
    let request = SmartFolderMutationRequest {
        repo_id: "eagle".into(),
        smart_folder_id: None,
        parent_id: None,
        name: "分批写来的".into(),
        query: EntryQuery::default(),
        inherits: true,
    };
    let at = Instant::now();
    let saved = bench
        .services
        .repository_interaction
        .create_smart_folder(request);
    saved.expect("存智能文件夹");
    println!("eagle 分批写仓库状态 {:?}", at.elapsed());
    let written = fs::read(root.join("metadata.json")).expect("metadata.json");
    let written: Value = serde_json::from_slice(&written).expect("JSON");
    assert_eq!(written["tagsGroups"].as_array().map(Vec::len), Some(100));
    assert_eq!(written["smartFolders"][0]["name"], "分批写来的");
}
