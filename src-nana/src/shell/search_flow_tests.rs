//! 查询结果从真的库到界面走一遍：归约排下的请求照产品派发给服务，结果再送回归约。
//!
//! 任务先排着，由测试决定什么时候跑，好在途中改条件、换资源库。
//!
//! 资源库的文件读写经真的插件宿主，和 `mixed_library_tests.rs` 一样要先打好插件包，会改当前目录，只能单独跑：
//!
//! ```text
//! yarn plugins:build:dev && yarn plugins:package
//! cargo test -p momobako-nana --lib search_flow -- --ignored
//! ```

use std::cell::RefCell;
use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use nana_ui::runtime::Task;

use crate::MomoBakoApplication;
use crate::backend::services::mutsuki_runner::{RepositoryCreate, RepositorySync};
use crate::backend::services::repository::{
    CollectionSaveRequest, EntryQuery, RepositoryMutationRequest, SearchSort,
    SmartFolderMutationRequest, SyncRequest,
};
use crate::dispatch::task_guard::TaskHost;
use crate::services::NativeServices;
use crate::shell::collections::heading::HeadingMessage;
use crate::shell::collections::{CollectionMessage, Place, Shelf, collection_message};
use crate::shell::{
    BatchMessage, FileRow, FilesMessage, MainRegion, ShellMessage, SidebarMessage, WorkspaceEffect,
};

const FILES: usize = 600;

/// 任务排着不跑的宿主。
#[derive(Default)]
struct WaitingHost {
    tasks: RefCell<VecDeque<Task<ShellMessage>>>,
    messages: RefCell<VecDeque<ShellMessage>>,
}

impl TaskHost for WaitingHost {
    fn submit(&self, task: Task<ShellMessage>) -> Result<(), String> {
        self.tasks.borrow_mut().push_back(task);
        Ok(())
    }

    fn deliver(&self, message: ShellMessage) {
        self.messages.borrow_mut().push_back(message);
    }

    fn from_threads(&self) -> Box<dyn Fn(ShellMessage) + Send + Sync> {
        unreachable!("服务没起来时不会另开线程")
    }

    fn scale_factor(&self) -> f32 {
        1.0
    }
}

struct Flow {
    app: MomoBakoApplication,
    host: WaitingHost,
    root: PathBuf,
}

impl Drop for Flow {
    fn drop(&mut self) {
        self.app.services = None;
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

impl Flow {
    /// 两个资源库各有 [`FILES`] 个文件，`first` 有一个按评分从高到低排的智能文件夹，开着它。
    fn start(name: &str) -> Self {
        let packages = Path::new(env!("CARGO_MANIFEST_DIR")).join("../External/Plugins/.packages");
        let root = std::env::temp_dir().join(format!("momobako-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let plugins = root.join(".service-data/plugins/builtin");
        std::fs::create_dir_all(&plugins).expect("插件目录");
        let packages = std::fs::read_dir(&packages).expect("先打好插件包");
        for package in packages.map(|package| package.expect("插件包")) {
            let file = package.file_name();
            if file.to_string_lossy().starts_with("local-filesystem") {
                std::fs::copy(package.path(), plugins.join(file)).expect("放插件包");
            }
        }
        std::env::set_current_dir(&root).expect("服务目录落在临时目录");
        let services = NativeServices::start().expect("启动服务");
        for repo in ["first", "second"] {
            let folder = root.join(repo);
            std::fs::create_dir_all(&folder).expect("资源库文件夹");
            for index in 0..FILES {
                let file = folder.join(format!("{index:03}.txt"));
                std::fs::write(file, format!("{repo}{index}")).expect("写文件");
            }
            let request = RepositoryMutationRequest {
                repo_id: Some(repo.into()),
                name: repo.into(),
                path: folder.to_string_lossy().into_owned(),
                backend_plugin_id: None,
                backend_config: None,
                skip_initial_sync: false,
            };
            services
                .tasks
                .run::<RepositoryCreate>(request)
                .expect("建资源库");
        }
        let query = EntryQuery {
            sort: vec![SearchSort {
                field: "rating".into(),
                direction: "desc".into(),
            }],
            ..EntryQuery::default()
        };
        let request = SmartFolderMutationRequest {
            repo_id: "first".into(),
            smart_folder_id: None,
            name: "全部".into(),
            query,
            parent_id: None,
            inherits: true,
        };
        services
            .repository_interaction
            .create_smart_folder(request)
            .expect("建智能文件夹");
        let listed = services.repository_query.list_repositories();
        let mut flow = Self {
            app: MomoBakoApplication {
                services: Some(services),
                ..MomoBakoApplication::default()
            },
            host: WaitingHost::default(),
            root,
        };
        flow.app.shell.workspace.prepare_initial_list();
        let generation = flow.app.shell.workspace.list_generation;
        flow.send(ShellMessage::WorkspaceListLoaded {
            generation,
            result: listed,
        });
        flow.select("first");
        flow.settle();
        crate::shell::data_load_tests::answer_settings(&mut flow.app.shell);
        flow
    }

    fn services(&self) -> &NativeServices {
        self.app.services.as_ref().expect("服务")
    }

    fn select(&mut self, repo_id: &str) {
        self.send(ShellMessage::SelectWorkspaceRepository(repo_id.into()));
    }

    /// 归约一条消息，把排下的请求派发出去。
    fn send(&mut self, message: ShellMessage) {
        self.app.shell.reduce(message);
        self.dispatch();
    }

    fn dispatch(&mut self) {
        // 记住的侧栏和资源库写在本机的设置目录里，不写。
        self.app.shell.workspace.effects.retain(|effect| {
            !matches!(
                effect,
                WorkspaceEffect::PersistSidebar | WorkspaceEffect::PersistLastRepository
            )
        });
        crate::dispatch::workspace::effects(&mut self.app, &self.host);
        crate::dispatch::sidebar::effects(&mut self.app, &self.host);
        crate::dispatch::files::effects(&mut self.app, &self.host);
    }

    /// 跑排在最前面的一个任务，结果先放着。没有任务时返回假。
    fn run_one(&self) -> bool {
        let Some(task) = self.host.tasks.borrow_mut().pop_front() else {
            return false;
        };
        let mut future = task.into_future();
        let polled = future
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()));
        match polled {
            Poll::Ready(message) => self.host.deliver(message),
            Poll::Pending => panic!("服务任务都是一次跑完的同步工作"),
        }
        true
    }

    /// 任务和消息都做完为止。
    fn settle(&mut self) {
        loop {
            let message = self.host.messages.borrow_mut().pop_front();
            match message {
                Some(message) => self.send(message),
                None if self.run_one() => {}
                None => return,
            }
        }
    }

    /// 时钟走这么久，到点的都派发。
    fn pass(&mut self, ms: u64) {
        crate::window_host::run_timers(&mut self.app.shell, ms);
        self.dispatch();
    }

    /// 露出来的是第几到第几张卡片。
    fn scroll(&mut self, range: std::ops::Range<usize>) {
        let rows = &self.rows()[range];
        let shown = rows.iter().map(|row| row.path.clone());
        let shown = shown.collect::<HashSet<_>>();
        self.app.shell.files.note_mounted_cards(shown);
        self.pass(200);
    }

    fn rows(&self) -> &[FileRow] {
        &self.app.shell.files.virtual_rows
    }

    fn open_smart_folder(&mut self) {
        let folders = self
            .services()
            .repository_interaction
            .list_smart_folders("first".into());
        let id = folders.expect("智能文件夹")[0]
            .folder
            .smart_folder_id
            .clone();
        self.send(ShellMessage::Sidebar(SidebarMessage::OpenSmartFolder(id)));
    }
}

#[test]
#[ignore = "要先打好插件包，见文件注释"]
fn search_results_follow_the_library() {
    let mut flow = Flow::start("search-flow");
    follows_scrolling_edits_and_deletes(&mut flow);
    // 眼前开着 `first`，两处的字都记在它名下。
    closing_does_not_wait_for_a_busy_library(&mut flow);
    drops_late_answers_of_another_library(&mut flow);
    shows_the_last_contents_and_catches_up(&mut flow);
    saves_what_is_being_typed_before_closing(&mut flow);
}

/// 正在写合集说明时关窗口：关掉以前写进资源库；写不成就先不关。
fn saves_what_is_being_typed_before_closing(flow: &mut Flow) {
    let collections = flow.services().collections.clone();
    let saved = collections.save_collection(CollectionSaveRequest {
        repo_id: "first".into(),
        name: Some("夏日企划".into()),
        ..CollectionSaveRequest::default()
    });
    let id = saved.expect("建合集").collection_id;
    let list = || collections.list_collections("first".into()).expect("合集");
    let shelf = Shelf {
        collections: list(),
        ..Shelf::default()
    };
    flow.app.shell.collections.show("first", shelf);
    let write = |flow: &mut Flow, text: &str| {
        let words = HeadingMessage::SetNote(Place::Collection(id.clone()), text.into());
        flow.app
            .shell
            .reduce(collection_message(CollectionMessage::Heading(words)));
    };
    write(flow, "过稿都在这");
    assert!(crate::window_host::save_before_close(&mut flow.app));
    let note = || {
        let list = list();
        let item = list.iter().find(|item| item.collection_id == id);
        item.and_then(|item| item.note.clone())
    };
    assert_eq!(note().as_deref(), Some("过稿都在这"));

    collections
        .delete_collection("first".into(), id.clone())
        .expect("别处删了");
    write(flow, "写到没有的地方");
    assert!(!crate::window_host::save_before_close(&mut flow.app));
    assert!(flow.app.shell.input.pending_close, "先问一句");
}

/// 别的事占着资源库时关窗口：等上约一秒就问一句，不把界面卡住；确认以后不再等。
fn closing_does_not_wait_for_a_busy_library(flow: &mut Flow) {
    let services = flow.services();
    let (collections, runtime) = (services.collections.clone(), services.runtime.clone());
    let make = |name: &str| {
        let request = CollectionSaveRequest {
            repo_id: "first".into(),
            name: Some(name.into()),
            ..CollectionSaveRequest::default()
        };
        let made = collections.save_collection(request);
        made.expect("建合集").collection_id
    };
    let ids = [make("甲"), make("乙")];
    let list = || collections.list_collections("first".into()).expect("合集");
    let shelf = Shelf {
        collections: list(),
        ..Shelf::default()
    };
    flow.app.shell.collections.show("first", shelf);
    let write_notes = |flow: &mut Flow, text: &str| {
        for id in &ids {
            let words = HeadingMessage::SetNote(Place::Collection(id.clone()), text.into());
            let words = collection_message(CollectionMessage::Heading(words));
            flow.app.shell.reduce(words);
        }
    };
    let quit = |flow: &mut Flow| {
        flow.app.shell.input.pending_close = false;
        let started = Instant::now();
        let quits = crate::window_host::may_quit(&mut flow.app);
        let took = started.elapsed();
        assert!(took < Duration::from_secs(2), "两处一共只等一秒：{took:?}");
        assert!(took > Duration::from_millis(800), "先等一会儿：{took:?}");
        assert!(!quits, "先问一句");
        let input = &flow.app.shell.input;
        assert!(input.pending_close && input.notice.contains("没存上"));
    };

    // 另一个进程拿着这个资源库的恢复锁。
    let library = &flow.app.shell.workspace.repositories;
    let library = library.iter().find(|repo| repo.repo_id == "first");
    let locks = Path::new(&library.expect("资源库").path).join(".momo/operations.lock");
    let lock = std::fs::File::open(locks).expect("恢复锁");
    lock.try_lock().expect("别的进程拿着");
    write_notes(flow, "没写");
    quit(flow);
    flow.app.shell.input.answer_close(false);
    drop(lock);
    // 没存上的不自己重试；放开以后再写一遍就存得进去。
    write_notes(flow, "没写");
    assert!(crate::window_host::save_before_close(&mut flow.app));
    let noted = |text: &str| {
        let list = list();
        let ours = list.iter().filter(|item| ids.contains(&item.collection_id));
        assert_eq!(
            ours.filter(|item| item.note.as_deref() == Some(text))
                .count(),
            2
        );
    };
    noted("没写");

    // 自己这边正占着写锁。
    let (held, holding) = std::sync::mpsc::channel();
    let (release, released) = std::sync::mpsc::channel::<()>();
    let busy = std::thread::spawn(move || {
        runtime.write(|_| {
            held.send(()).expect("占上了");
            // 界面真的一直等着时也要能结束，好看出是失败。
            let _ = released.recv_timeout(Duration::from_secs(10));
            Ok(())
        })
    });
    holding.recv().expect("占上了");
    write_notes(flow, "没写完");
    quit(flow);
    flow.app.shell.input.answer_close(true);
    let started = Instant::now();
    assert!(crate::window_host::save_before_close(&mut flow.app));
    assert!(started.elapsed() < Duration::from_millis(500), "确认过了");
    release.send(()).expect("放开");
    busy.join().expect("线程").expect("写完");
    // 没有悄悄写进去。
    noted("没写");
}

/// 打开、滚动取内容、改评分后重查、别处删了文件。
fn follows_scrolling_edits_and_deletes(flow: &mut Flow) {
    flow.open_smart_folder();
    flow.settle();
    assert_eq!(flow.rows().len(), FILES);
    assert!(!flow.rows()[0].blank(), "开头一批随清单来");
    assert!(flow.rows()[400].blank());

    flow.scroll(400..420);
    flow.settle();
    assert!(!flow.rows()[410].blank(), "露出来的读回来了");
    assert!(flow.rows()[590].blank(), "没露出来的不读");

    // 打了分先只改这一行，不在手底下换次序；接着读内容时发现版本变了，重查以后换到最前面。
    let path = flow.rows()[410].path.clone();
    let rate = BatchMessage::RateRow {
        path: path.clone(),
        rating: 5,
    };
    flow.send(ShellMessage::Files(FilesMessage::Batch(rate)));
    flow.settle();
    assert_eq!(flow.rows()[410].metadata.get("rating"), Some(&5.into()));
    flow.scroll(450..470);
    flow.settle();
    flow.pass(2_000);
    flow.settle();
    assert_eq!(flow.rows()[0].path, path);
    assert_eq!(flow.rows()[0].metadata.get("rating"), Some(&5.into()));
    assert_eq!(flow.rows().len(), FILES);

    // 别处删了一个还没读到的：取内容时发现，当场去掉，再重查一次。
    let gone = flow.rows()[590].path.clone();
    assert!(flow.rows()[590].blank());
    std::fs::remove_file(flow.root.join("first").join(&gone)).expect("删文件");
    let sync = SyncRequest {
        repo_id: "first".into(),
    };
    let tasks = flow.services().tasks.clone();
    tasks.run::<RepositorySync>(sync).expect("同步");
    flow.scroll(580..600);
    flow.settle();
    assert_eq!(flow.rows().len(), FILES - 1);
    assert!(flow.rows().iter().all(|row| row.path != gone));
    flow.pass(2_000);
    flow.settle();
    assert_eq!(flow.rows().len(), FILES - 1);
    assert_eq!(flow.rows()[0].path, path);
}

/// 查询和取内容还在途时换了资源库：晚到的都不用。
fn drops_late_answers_of_another_library(flow: &mut Flow) {
    flow.open_smart_folder();
    assert!(flow.run_one(), "查询做完了，结果还没到界面");
    flow.select("second");
    flow.settle();
    let shell = &flow.app.shell;
    assert_eq!(shell.workspace.active_repo_id.as_deref(), Some("second"));
    assert!(flow.rows().is_empty(), "上一个资源库的结果不落到这个上");
    assert_eq!(shell.files.rows.len(), 200, "首屏目录一页");

    flow.select("first");
    flow.settle();
    flow.open_smart_folder();
    flow.settle();
    flow.scroll(400..420);
    assert!(flow.run_one(), "内容读完了，还没到界面");
    flow.select("second");
    flow.settle();
    assert!(flow.rows().is_empty());
    assert!(flow.app.shell.status.failure().is_none());
}

/// 换回同步过的资源库：先看到上次的内容，不等同步；这时外面加了一个文件，后台同步做完它自己出现，选中的还选着。
fn shows_the_last_contents_and_catches_up(flow: &mut Flow) {
    let added = "000-新来的.txt";
    flow.select("first");
    while flow.app.shell.workspace.quiet_sync.is_none() {
        let message = flow.host.messages.borrow_mut().pop_front();
        match message {
            Some(message) => flow.send(message),
            None => assert!(flow.run_one(), "没有开始后台同步"),
        }
    }
    let shell = &flow.app.shell;
    assert_eq!(shell.workspace.main_region(), MainRegion::HasRepository);
    assert_eq!(shell.files.rows.len(), 200, "同步以前已经有内容");
    assert!(shell.files.rows.iter().all(|row| row.path != added));
    let selected = shell.files.rows[3].path.clone();
    flow.send(ShellMessage::Files(FilesMessage::ActivateRow(
        selected.clone(),
    )));
    std::fs::write(flow.root.join("first").join(added), "新来的").expect("外面加文件");
    flow.settle();
    let shell = &flow.app.shell;
    assert_eq!(shell.workspace.quiet_sync, None);
    assert!(shell.files.rows.iter().any(|row| row.path == added));
    assert_eq!(shell.files.selected_paths(), [selected]);
    assert!(shell.status.failure().is_none());

    // 再打开一次没有变化，不重读。
    flow.select("second");
    flow.settle();
    assert_eq!(flow.app.shell.workspace.quiet_sync, None);
    assert_eq!(flow.app.shell.files.rows.len(), 200);
}
