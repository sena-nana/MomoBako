//! 取用的归约：各个出口交什么、备文件的先后、打开方式的记忆、导出从选去处到收尾。

use super::super::files::{FileRow, FilesMessage};
use super::super::input::{HeldModifiers, InputMessage};
use super::*;
use crate::backend::services::repository::{TakeFailure, TakeNaming, TakenFile};
use crate::host_api::{HostInputRequest, HostRequest};
use crate::open_with::AppEntry;

const VIDEO: &str = "晨雾山谷.mp4";
const PLANT: &str = "植物速写.png";
const PERSON: &str = "人物参考 04.png";

fn chosen() -> ShellViewModel {
    crate::shell::acceptance_scene("live-take")
}

fn send(model: &mut ShellViewModel, message: TakeMessage) {
    model.reduce(ShellMessage::Take(message));
}

fn export(model: &mut ShellViewModel, message: ExportMessage) {
    send(model, TakeMessage::Export(message));
}

/// 只选这一个。
fn select(model: &mut ShellViewModel, path: &str) {
    model.input.modifiers = HeldModifiers::default();
    model.reduce(ShellMessage::Files(FilesMessage::ActivateRow(path.into())));
    model.files.take_effects();
}

fn at(name: &str) -> String {
    super::super::input::resolve_entry_absolute(&chosen(), name)
}

/// 唯一的一个请求。
fn only(model: &mut ShellViewModel) -> TakeEffect {
    let mut effects = model.take.take_effects();
    assert_eq!(effects.len(), 1, "{effects:?}");
    effects.remove(0)
}

fn prepare(model: &mut ShellViewModel) -> (u64, TakeRequest) {
    match only(model) {
        TakeEffect::Prepare {
            ticket, request, ..
        } => (ticket, request),
        other => panic!("应该先备文件：{other:?}"),
    }
}

fn running(model: &mut ShellViewModel) -> (u64, TakeRequest) {
    match only(model) {
        TakeEffect::Export {
            ticket, request, ..
        } => (ticket, request),
        other => panic!("应该开始导出：{other:?}"),
    }
}

fn offer(model: &mut ShellViewModel) -> ClipboardOffer {
    match only(model) {
        TakeEffect::Clipboard { offer, .. } => offer,
        other => panic!("应该写剪贴板：{other:?}"),
    }
}

fn staged(paths: &[&str]) -> TakeResponse {
    let file = |path: &&str| TakenFile {
        source: leaf(path).into(),
        path: (*path).into(),
        ..TakenFile::default()
    };
    TakeResponse {
        files: paths.iter().map(file).collect(),
        ..TakeResponse::default()
    }
}

fn dragged(model: &mut ShellViewModel) -> Vec<String> {
    let requests = std::mem::take(&mut model.input.host_requests);
    match requests.as_slice() {
        [HostRequest::Input(HostInputRequest::DragOut { paths })] => paths.clone(),
        other => panic!("应该拖出：{other:?}"),
    }
}

/// 换成放在网盘上的资源库，来源没有下载动作。
fn online() -> ShellViewModel {
    let mut model = chosen();
    for repository in &mut model.workspace.repositories {
        repository.backend_plugin_id = "momobako.source.webdav".into();
        repository.capabilities.clear();
    }
    model
}

fn trouble(model: &ShellViewModel) -> String {
    let failure = model.status.failure();
    failure.map(|one| one.message.clone()).unwrap_or_default()
}

#[test]
fn several_local_files_go_straight_to_the_clipboard() {
    let mut model = chosen();
    send(&mut model, TakeMessage::Copy);
    let offer = offer(&mut model);
    assert_eq!(offer.files, [at(VIDEO), at(PLANT), at(PERSON)]);
    assert!(offer.text.is_empty(), "没有网址时写的那一刻再填路径");
    assert_eq!(offer.picture, None);

    send(&mut model, TakeMessage::CopyPaths);
    let paths = self::offer(&mut model);
    assert!(paths.files.is_empty() && paths.text == offer.files.join("\n"));
}

/// 单张图等画面做好了再写；有网址时文字是网址。
#[test]
fn one_picture_is_copied_with_its_pixels() {
    let mut model = chosen();
    select(&mut model, PLANT);
    let row = model.files.rows.iter_mut().find(|row| row.path == PLANT);
    row.expect("植物速写")
        .metadata
        .insert("sourceUrl".into(), "https://example.com/plant".into());
    send(&mut model, TakeMessage::Copy);
    let (ticket, request) = prepare(&mut model);
    assert!(request.picture && request.target == TakeTarget::Staging);
    let mut response = staged(&["C:\\acceptance\\植物速写.png"]);
    response.picture = Some("C:\\暂存\\1.png".into());
    let result = Ok(response);
    send(&mut model, TakeMessage::Prepared { ticket, result });
    let offer = offer(&mut model);
    assert_eq!(offer.picture.as_deref(), Some("C:\\暂存\\1.png"));
    assert_eq!(offer.text, "https://example.com/plant");
}

/// 后一次顶掉前一次，取消了的结果回来也不交。
#[test]
fn stale_and_cancelled_files_are_dropped() {
    let mut model = chosen();
    select(&mut model, PLANT);
    send(&mut model, TakeMessage::Copy);
    let (first, _) = prepare(&mut model);
    select(&mut model, PERSON);
    send(&mut model, TakeMessage::Copy);
    let effects = model.take.take_effects();
    let [
        TakeEffect::Cancel { ticket: stopped },
        TakeEffect::Prepare { ticket: second, .. },
    ] = effects.as_slice()
    else {
        panic!("先取消前一次再备：{effects:?}");
    };
    assert_eq!(*stopped, first);
    let second = *second;
    let done = |ticket| TakeMessage::Prepared {
        ticket,
        result: Ok(staged(&["C:\\a.png"])),
    };
    send(&mut model, done(first));
    assert!(model.take.take_effects().is_empty(), "前一次的不要了");
    send(&mut model, TakeMessage::CancelPrepare);
    assert_eq!(only(&mut model), TakeEffect::Cancel { ticket: second });
    send(&mut model, done(second));
    assert!(model.take.take_effects().is_empty(), "取消了的也不要");
    assert!(model.status.failure().is_none());
}

#[test]
fn failures_say_which_exit_and_which_file() {
    let mut model = chosen();
    select(&mut model, PLANT);
    send(&mut model, TakeMessage::Copy);
    let (ticket, _) = prepare(&mut model);
    let result = Err("磁盘空间不够：要 3 MB，只剩 1 MB。".into());
    send(&mut model, TakeMessage::Prepared { ticket, result });
    assert!(trouble(&model).starts_with("没复制成：磁盘空间不够"));

    // 一部分没取到：取到的照样交，没取到的说一声。
    send(&mut model, TakeMessage::Copy);
    let (ticket, _) = prepare(&mut model);
    let mut response = staged(&["C:\\a.png"]);
    response.failed.push(TakeFailure {
        path: "云盘/b.png".into(),
        reason: "网络断了".into(),
    });
    let result = Ok(response);
    send(&mut model, TakeMessage::Prepared { ticket, result });
    assert_eq!(offer(&mut model).files, ["C:\\a.png"]);
    assert_eq!(trouble(&model), "「b.png」没取到：网络断了");
}

/// 来源资源库里没有本地文件又没有下载动作的，直接说取不到。
#[test]
fn online_entries_without_a_download_are_refused() {
    let mut model = online();
    send(&mut model, TakeMessage::Copy);
    assert!(model.take.take_effects().is_empty());
    assert!(
        trouble(&model).contains("都不在这台电脑上"),
        "{}",
        trouble(&model)
    );
    send(&mut model, TakeMessage::CopyPaths);
    assert!(trouble(&model).contains("没有本地路径"));
}

/// 来源插件给了下载动作时，请求里带着它，文件由后端下载。
#[test]
fn online_entries_are_downloaded_first() {
    let mut model = crate::shell::acceptance_scene("source-download-target");
    let path = model.files.rows.iter().find(|row| row.kind == "file");
    let path = path.expect("来源里的曲目").path.clone();
    hand(&mut model, &[path], Exit::Drag);
    let (ticket, request) = prepare(&mut model);
    let download = request.items[0].download.as_ref().expect("带着下载动作");
    assert_eq!(download.method, "media.downloadTrackPackage");
    assert!(request.urgent, "拖着的不排在复制后面");
    let result = Ok(staged(&["C:\\暂存\\夜曲.flac"]));
    send(&mut model, TakeMessage::Prepared { ticket, result });
    assert_eq!(dragged(&mut model), ["C:\\暂存\\夜曲.flac"]);
}

/// 在线的要等一会儿，详情里说到哪了，可以不等。
#[test]
fn waiting_for_a_download_is_shown_and_can_be_stopped() {
    let mut model = crate::shell::acceptance_scene("take-preparing");
    assert_eq!(preparing_text(&model), "正在备文件，晴天.mp3");
    let task = model
        .task_progress
        .iter_mut()
        .find(|task| task.phase.is_some());
    let task = task.expect("正在备的");
    (task.phase, task.status) = (None, "queued".into());
    assert!(preparing_text(&model).contains("前面还在备"));
    send(&mut model, TakeMessage::CancelPrepare);
    assert!(matches!(only(&mut model), TakeEffect::Cancel { .. }));
    assert_eq!(preparing_text(&model), "");
}

/// 还在备的复制等的是粘贴，拖出、打开别的不碍它；打开和拖出后面交了别的就作废，不会过一会儿突然弹出来。
#[test]
fn a_waiting_copy_survives_drags_and_opens() {
    let mut model = chosen();
    let inside = |name: &str| [format!("包.zip//{name}")];
    let mut begin = |name: &str, exit| {
        hand(&mut model, &inside(name), exit);
        let mut effects = model.take.take_effects().into_iter();
        let mut stopped = Vec::new();
        loop {
            match effects.next() {
                Some(TakeEffect::Cancel { ticket }) => stopped.push(ticket),
                Some(TakeEffect::Prepare { ticket, .. }) => return (stopped, ticket),
                other => panic!("{other:?}"),
            }
        }
    };
    let (none, copy) = begin("a.txt", Exit::Clipboard);
    assert!(none.is_empty());
    let (none, drag) = begin("b.txt", Exit::Drag);
    assert!(none.is_empty(), "复制还等着");
    let (stopped, open) = begin("c.txt", Exit::Open(None));
    assert_eq!(stopped, [drag]);
    let (stopped, again) = begin("d.txt", Exit::Clipboard);
    assert_eq!(stopped, [copy, open], "新的复制把前面的都顶掉");
    let done = |ticket| TakeMessage::Prepared {
        ticket,
        result: Ok(staged(&["C:\\暂存\\a.txt"])),
    };
    for ticket in [copy, drag, open] {
        send(&mut model, done(ticket));
    }
    assert!(model.take.take_effects().is_empty() && model.input.host_requests.is_empty());
    hand(&mut model, &inside("e.txt"), Exit::Drag);
    model.take.take_effects();
    send(&mut model, done(again));
    assert_eq!(offer(&mut model).files, ["C:\\暂存\\a.txt"]);
}

/// 前一次复制的画面还在备，又复制了别的：前一次马上作废，两次的先后也记着，写的时候再核对。
#[test]
fn a_direct_copy_replaces_one_still_being_prepared() {
    let mut model = chosen();
    let several = model.files.selected_paths().to_vec();
    select(&mut model, PLANT);
    send(&mut model, TakeMessage::Copy);
    let (first, _) = prepare(&mut model);
    model.files.set_selected_paths(several);
    for message in [TakeMessage::Copy, TakeMessage::CopyPaths] {
        send(&mut model, message.clone());
        let effects = model.take.take_effects();
        assert!(
            matches!(
                effects.as_slice(),
                [TakeEffect::Cancel { ticket }, TakeEffect::Clipboard { .. }] if *ticket == first
            ) || matches!(message, TakeMessage::CopyPaths) && effects.len() == 1,
            "{effects:?}"
        );
    }
    let mut response = staged(&["C:\\a.png"]);
    response.picture = Some("C:\\暂存\\1.png".into());
    let result = Ok(response);
    let late = TakeMessage::Prepared {
        ticket: first,
        result,
    };
    send(&mut model, late);
    assert!(model.take.take_effects().is_empty(), "迟到的不盖掉后一次");
}

/// 备文件时松了手，再拖一次用备好的那份，不再下载；换了库、原件变了或者清掉了就重新备。
#[test]
fn files_prepared_for_a_drag_are_kept_for_the_next_one() {
    let folder = std::env::temp_dir().join(format!("momobako-take-kept-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let (pack, taken) = (folder.join("a.zip"), folder.join("1.png"));
    std::fs::write(&pack, b"pack").unwrap();
    std::fs::write(&taken, b"taken").unwrap();
    let place = taken.display().to_string();
    let mut model = chosen();
    let row = model.files.rows.iter_mut().find(|row| row.path == PLANT);
    row.unwrap().local_absolute_path = Some(pack.display().to_string());
    // 包里的一项，原件是那个包。
    let mut inside = model.files.rows[0].clone();
    inside.path = format!("{PLANT}//1.png");
    model.files.rows.push(inside);
    let paths = [format!("{PLANT}//1.png")];
    let drag = |model: &mut ShellViewModel| {
        hand(model, &paths, Exit::Drag);
        match model.take.take_effects().pop() {
            Some(TakeEffect::Prepare { ticket, .. }) => Some(ticket),
            None => None,
            other => panic!("{other:?}"),
        }
    };
    let done = |model: &mut ShellViewModel, ticket| {
        let result = Ok(staged(&[&place]));
        send(model, TakeMessage::Prepared { ticket, result });
        assert_eq!(dragged(model), [place.clone()]);
    };
    let ticket = drag(&mut model).expect("先备一次");
    done(&mut model, ticket);
    assert_eq!(drag(&mut model), None, "接着用备好的");
    assert_eq!(dragged(&mut model), [place.clone()]);

    std::fs::write(&pack, b"another pack").unwrap();
    let ticket = drag(&mut model).expect("包变了要重新备");
    done(&mut model, ticket);
    model.take.forget_kept();
    let ticket = drag(&mut model).expect("换过库要重新备");
    done(&mut model, ticket);
    std::fs::remove_dir_all(&folder).unwrap();
    assert!(drag(&mut model).is_some(), "清掉了就重新备");
}

/// 几项里只有一个取不到时，别的照样备，取不到的交给后端说明。
#[test]
fn one_unreachable_entry_does_not_stop_the_rest() {
    let mut model = online();
    let row = model.files.rows.iter_mut().find(|row| row.path == PLANT);
    row.unwrap().local_absolute_path = Some("C:\\缓存\\1.png".into());
    send(&mut model, TakeMessage::Copy);
    let (_, request) = prepare(&mut model);
    assert_eq!(request.items.len(), 3);
}

/// 从压缩包里取出来的一份交给别的软件时，说一声改了不会存回来；已经不在的文件也说。
#[test]
fn temporary_copies_and_missing_files_are_mentioned() {
    let mut model = chosen();
    hand(&mut model, &["包.zip//a.txt".into()], Exit::Open(None));
    let (ticket, _) = prepare(&mut model);
    let result = Ok(staged(&["C:\\暂存\\a.txt"]));
    send(&mut model, TakeMessage::Prepared { ticket, result });
    assert!(trouble(&model).contains("不会存回资源库"));
    let delivered = |lost: &[&str]| TakeMessage::Delivered {
        what: "没复制成",
        result: Ok(Written {
            lost: lost.iter().map(|file| (*file).to_string()).collect(),
            overtaken: false,
        }),
    };
    send(&mut model, delivered(&["C:\\库\\b.png", "C:\\库\\c.png"]));
    assert_eq!(trouble(&model), "「b.png」等 2 个文件不在了，没有带上");
    let overtaken = Written {
        overtaken: true,
        ..Written::default()
    };
    let what = "没复制成";
    let result = Ok(overtaken);
    send(&mut model, TakeMessage::Delivered { what, result });
    assert!(trouble(&model).contains("别的软件里又复制过"));
}

/// 十万个全选：各处要用的都算得出来，选择没变时详情接着用上一次的，不重算。
#[test]
fn a_hundred_thousand_chosen_files_stay_quick() {
    const MANY: usize = 100_000;
    let mut model = chosen();
    let sample = model.files.rows.iter().find(|row| row.path == PLANT);
    let sample = sample.unwrap().clone();
    let rows = (0..MANY).map(|at| {
        let mut row = sample.clone();
        row.path = format!("{at}.png");
        row
    });
    model.files.rows = rows.collect();
    let paths = model.files.rows.iter().rev().map(|row| row.path.clone());
    model.files.set_selected_paths(paths.collect());
    // 按平方算要几十秒；线性的调试版也就一两秒。
    let started = std::time::Instant::now();
    assert!(can_take(&model));
    let chosen = chosen_paths(&model);
    assert!(chosen.len() == MANY && chosen[1] == "1.png", "按列表的先后");
    assert_eq!(picks(&model, &chosen).len(), MANY);
    let view = ExportView::card(&model);
    assert_eq!(view.button, format!("导出 {MANY} 项"));
    assert_eq!(open_label(&model), "用 Photoshop 打开");
    assert!(started.elapsed() < std::time::Duration::from_secs(20));

    let kind = |model: &ShellViewModel| {
        let again = || panic!("选择没变，不该重算");
        model.take.kind.get(chosen_key(model), String::new(), again)
    };
    assert_eq!(*kind(&model), "png");
    assert_eq!(ExportView::card(&model), view);
    // 缩略图陆续回来不算，图片的宽高变了、列表或选择变了才重算。
    model
        .files
        .note_thumbnail_saved("5.png", Some("C:\\缓存\\5.webp".into()), false);
    assert!(model.files.rows[5].thumbnail_path.is_some());
    assert_eq!(*kind(&model), "png");
    let measured = chosen_key(&model).into_owned();
    let (path, sized) = ("5.png", |row: &mut FileRow| row.pixel_width += 1);
    model.files.rows.edit_where(|row| row.path == path, sized);
    assert!(measured != chosen_key(&model));
    model.files.rows[0].size_bytes += 100_000_000;
    assert_ne!(ExportView::card(&model).estimate, "");
    model
        .files
        .set_selected_paths(vec!["1.png".into(), "2.png".into()]);
    assert_eq!(ExportView::card(&model).button, "导出 2 项");
}

/// 藏着的画质不起作用；压缩包的结果说清楚存成了哪个、取消了还剩什么。
#[test]
fn hidden_quality_and_archive_results_are_told_as_they_are() {
    let mut model = chosen();
    let original = ExportMessage::Format {
        format: None,
        plugin_id: None,
    };
    export(&mut model, original);
    model.settings.export.place = Some("D:\\交付.zip".into());
    model.settings.export.archive = true;
    export(&mut model, ExportMessage::Run);
    let (ticket, request) = running(&mut model);
    let convert = request.convert.expect("还是要改大小");
    assert_eq!((convert.format, convert.quality), (None, None));
    let cancelled = Err(CANCELLED.to_string());
    export(
        &mut model,
        ExportMessage::Finished {
            ticket,
            result: cancelled,
        },
    );
    let view = ExportView::card(&model);
    assert_eq!(view.trouble, ["取消了，没写完的压缩包已经删掉"]);

    export(&mut model, ExportMessage::Run);
    let (ticket, _) = running(&mut model);
    let mut response = staged(&["a.png"]);
    response.output = Some("D:\\交付 (2).zip".into());
    let result = Ok(response);
    export(&mut model, ExportMessage::Finished { ticket, result });
    let done = ExportView::card(&model).done;
    assert!(
        done.ends_with("原来的「交付.zip」没动，这次存成「交付 (2).zip」"),
        "{done}"
    );
}

/// 几种文件混着选：各用各自平时的软件，同一个软件一次交过去。
#[test]
fn mixed_files_open_with_their_usual_apps() {
    let mut model = chosen();
    assert_eq!(open_label(&model), "用平时的软件打开");
    send(&mut model, TakeMessage::OpenUsual);
    let open = TakeEffect::Open {
        app: "photoshop".into(),
        extension: "png".into(),
        files: vec![at(PLANT), at(PERSON)],
    };
    assert_eq!(only(&mut model), open);
    assert!(matches!(
        model.input.host_requests.as_slice(),
        [HostRequest::OpenExternal(request)] if request.target == at(VIDEO) && !request.reveal
    ));
    select(&mut model, PLANT);
    assert_eq!(open_label(&model), "用 Photoshop 打开");

    // 双击和右键的「打开」也认这个。
    model.input.host_requests.clear();
    model.reduce(ShellMessage::Input(InputMessage::OpenEntry {
        has_repo: true,
        absolute_path: at(PLANT),
        path: PLANT.into(),
    }));
    assert!(matches!(only(&mut model), TakeEffect::Open { app, .. } if app == "photoshop"));
}

#[test]
fn too_many_windows_are_refused() {
    let mut model = chosen();
    let files = (0..=MOST_WINDOWS).map(|at| format!("C:\\{at}.txt"));
    open_files(&mut model, None, files.collect());
    assert!(model.input.host_requests.is_empty());
    assert!(trouble(&model).contains("一次最多打开 15 个"));
}

/// 选了软件就记住这种文件都用它；「只用这一次」不记；选回系统默认就不再记着。
#[test]
fn the_chosen_app_is_remembered_by_extension() {
    let mut model = crate::shell::acceptance_scene("live-open-with");
    let view = OpenView::project(&model);
    let names = view.rows.iter().map(|row| row.app.name.as_str());
    assert_eq!(names.collect::<Vec<_>>(), ["Photoshop", "画图", "Krita"]);
    assert!(view.open && view.rows[0].usual && view.rows[0].note == "PNG 都用它");
    let app = |id: &str| AppEntry {
        id: id.into(),
        name: id.into(),
        system: id == SYSTEM_DEFAULT,
    };
    let use_app = |model: &mut ShellViewModel, id: &str| {
        send(model, TakeMessage::OpenWith(OpenMessage::Toggle(true)));
        send(model, TakeMessage::OpenWith(OpenMessage::Use(app(id))));
    };
    send(&mut model, TakeMessage::OpenWith(OpenMessage::ToggleOnce));
    let once = OpenMessage::Use(app("krita"));
    send(&mut model, TakeMessage::OpenWith(once));
    assert!(matches!(only(&mut model), TakeEffect::Open { app, .. } if app == "krita"));
    assert_eq!(
        model.settings.open_with["png"].id, "photoshop",
        "只用这一次"
    );
    assert!(!OpenView::project(&model).open, "选完就收起");

    use_app(&mut model, "krita");
    assert_eq!(model.settings.open_with["png"].id, "krita");
    model.input.host_requests.clear();
    use_app(&mut model, SYSTEM_DEFAULT);
    assert!(!model.settings.open_with.contains_key("png"));
    assert_eq!(model.input.host_requests.len(), 1, "系统默认的走系统打开");

    // 自己找的软件也记住，单子里列得出来。
    let found = OpenMessage::Found(Some("/opt/看图.exe".into()));
    send(&mut model, TakeMessage::OpenWith(found));
    send(&mut model, TakeMessage::OpenWith(OpenMessage::Toggle(true)));
    let view = OpenView::project(&model);
    assert_eq!((view.name.as_str(), view.rows.len()), ("看图", 4));
}

/// 还没有去处时先问放到哪，选好接着导；换了主意不选就什么也不做。
#[test]
fn exporting_asks_for_a_place_once() {
    let mut model = chosen();
    model.settings.export.place = None;
    export(&mut model, ExportMessage::Run);
    assert!(model.take.take_effects().is_empty());
    let placed = |path: Option<&str>, archive| ExportMessage::Placed {
        path: path.map(str::to_string),
        archive,
    };
    export(&mut model, placed(None, false));
    export(&mut model, placed(Some("D:\\交付"), false));
    assert!(
        model.take.take_effects().is_empty(),
        "上一次没选，这次不接着导"
    );
    model.settings.export.place = None;
    export(&mut model, ExportMessage::Run);
    export(&mut model, placed(Some("D:\\交付"), false));
    let (_, request) = running(&mut model);
    let items = request.items.iter().map(|item| item.path.as_str());
    assert_eq!(items.collect::<Vec<_>>(), [VIDEO, PLANT, PERSON]);
    let convert = request.convert.expect("上次存成 JPEG");
    assert_eq!(
        (convert.format.as_deref(), convert.max_edge, convert.quality),
        (Some("jpeg"), Some(2000), Some(85))
    );
    assert_eq!(
        request.target,
        TakeTarget::Folder {
            path: "D:\\交付".into(),
            naming: TakeNaming::Original,
            metadata: false,
        }
    );
    export(&mut model, placed(Some("D:\\交付"), true));
    assert_eq!(model.settings.export.place.as_deref(), Some("D:\\交付.zip"));
}

#[test]
fn an_export_runs_once_reports_and_can_be_cancelled() {
    let mut model = chosen();
    export(&mut model, ExportMessage::Run);
    let (ticket, _) = running(&mut model);
    export(&mut model, ExportMessage::Run);
    assert!(model.take.take_effects().is_empty(), "同时只有一次");
    export(&mut model, ExportMessage::Cancel);
    assert_eq!(only(&mut model), TakeEffect::Cancel { ticket });
    export(&mut model, ExportMessage::Cancel);
    assert!(model.take.take_effects().is_empty(), "正在取消");
    let finished = |ticket, result| ExportMessage::Finished { ticket, result };
    export(&mut model, finished(ticket + 9, Err("别的".into())));
    assert!(ExportView::card(&model).running.is_some(), "不认识的号不算");
    let cancelled = Err("repository operation cancelled".to_string());
    export(&mut model, finished(ticket, cancelled));
    let view = ExportView::card(&model);
    assert!(view.running.is_none() && view.trouble == ["取消了，已经写好的留着"]);
    assert!(model.status.failure().is_none(), "人还在看，不再占状态区");

    // 导的时候去看别的了：没成的写到状态区。
    export(&mut model, ExportMessage::Run);
    let (ticket, _) = running(&mut model);
    select(&mut model, PLANT);
    export(&mut model, finished(ticket, Err("盘满了".into())));
    assert_eq!(trouble(&model), "没导出成：盘满了");
}

#[test]
fn the_card_says_what_will_and_did_happen() {
    let view = ExportView::card(&chosen());
    assert_eq!(view.button, "导出 3 项");
    assert_eq!((view.format.as_str(), view.asks_quality), ("JPEG", true));
    assert_eq!(view.place, "桌面\\交付");
    assert!(view.estimate.starts_with("约 "), "{}", view.estimate);
    assert_eq!(
        view.note,
        "「晨雾山谷」是视频，转不成 JPEG，会照原样复制过去"
    );
    let view = ExportView::card(&crate::shell::acceptance_scene("take-exported"));
    assert!(view.done.starts_with("导出了 2 个") && view.output);
    assert_eq!(
        view.trouble,
        ["「人物参考 04.png」没导出来：图片打不开，文件可能坏了"]
    );
    // 插件写的格式排在宿主的后面，选了以后插件停了就退回原来的格式。
    let mut model = chosen();
    let format = view.formats.last().expect("插件写的格式").clone();
    assert!(format.plugin_id.is_some(), "{format:?}");
    let choice = ExportMessage::Format {
        format: format.id,
        plugin_id: format.plugin_id,
    };
    export(&mut model, choice);
    assert_eq!(ExportView::card(&model).format, format.label);
    model.admin.plugins.clear();
    assert_eq!(ExportView::card(&model).format, "原来的格式");
}

/// 整个资源库从弹层里导，关掉对话框不停，Esc 也只是关掉。
#[test]
fn a_library_export_outlives_its_dialog() {
    let mut model = chosen();
    export(&mut model, ExportMessage::OpenLibrary);
    let view = ExportView::dialog(&model).expect("对话框开着");
    assert_eq!(view.button, "导出整个资源库");
    assert!(!view.names, "整库照原来的名字");
    assert!(view.limits.contains("没有标签、分组和历史"));
    export(&mut model, ExportMessage::Metadata(true));
    let limits = ExportView::dialog(&model).expect("对话框开着").limits;
    assert!(limits.starts_with("带上标签") && limits.contains("不能当备份用"));
    assert!(!ExportView::card(&model).shown, "同一时间只有一处能改");
    export(&mut model, ExportMessage::Run);
    let (_, request) = running(&mut model);
    assert_eq!(request.items.len(), 1);
    assert_eq!(request.items[0].path, "");
    export(&mut model, ExportMessage::Close);
    assert!(ExportView::dialog(&model).is_none());
    assert!(ExportView::card(&model).running.is_some(), "接着导");
}

#[test]
fn nothing_is_taken_from_the_trash_or_from_no_selection() {
    let mut model = chosen();
    model.workspace.panel = crate::shell::workspace::WorkspacePanel::Trash;
    assert!(!can_take(&model));
    send(&mut model, TakeMessage::Copy);
    export(&mut model, ExportMessage::OpenSelected);
    assert!(model.take.take_effects().is_empty() && model.take.export.dialog.is_none());
    assert!(!can_take(&crate::shell::acceptance_scene(
        "live-files-plain"
    )));
}

/// 折成一张卡片的手动组：点一下卡片，拿的就是整组的文件。
#[test]
fn a_folded_manual_group_is_taken_whole() {
    let mut model = crate::shell::acceptance_scene("files-manual-group");
    let members = chosen_paths(&model);
    assert!(members.len() > 1);
    model.files.set_selected_paths(Vec::new());
    select(&mut model, &members[1]);
    assert_eq!(chosen_paths(&model), members);
    let view = ExportView::card(&model);
    assert_eq!(view.button, format!("导出 {} 项", members.len()));
}

/// 拖几百个本机文件：由后端看它们还在不在，备回来就交，不留着给下一次。
#[test]
fn a_big_drag_is_checked_by_the_backend() {
    let mut model = chosen();
    let sample = model.files.rows.iter().find(|row| row.path == PLANT);
    let sample = sample.unwrap().clone();
    let rows = (0..=crate::drag_out::CHECKED_HERE).map(|at| {
        let mut row = sample.clone();
        row.path = format!("{at}.png");
        row
    });
    model.files.rows = rows.collect();
    let paths = model.files.rows.iter().map(|row| row.path.clone());
    let paths = paths.collect::<Vec<_>>();
    hand(&mut model, &paths[1..], Exit::Drag);
    assert_eq!(dragged(&mut model).len(), crate::drag_out::CHECKED_HERE);
    for _ in 0..2 {
        hand(&mut model, &paths, Exit::Drag);
        let (ticket, request) = prepare(&mut model);
        assert_eq!(request.items.len(), paths.len());
        let result = Ok(staged(&["C:\\库\\1.png"]));
        send(&mut model, TakeMessage::Prepared { ticket, result });
        assert_eq!(dragged(&mut model), ["C:\\库\\1.png"]);
    }
}
