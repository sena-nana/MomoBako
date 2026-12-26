//! 常驻壳层视图的回归。
//!
//! 一是输入法：标题栏搜索框和对话框输入框在组合输入中时，日志、缩略图、任务、播放消息和动效帧
//! 都不能换掉输入框节点、打断预编辑；组合结束后延后的浮层按最新状态补挂，焦点回到输入框。
//! 二是热路径：动效帧和播放推进只改绑定的字段，内容一次都不重挂。
//! 三是一致性：一串消息增量同步之后，文档和同一 ViewModel 新挂的文档无障碍树相同。
//! 四是收敛：视图量到尺寸后发回的消息归约、同步几轮就停，不在每帧重建。
//! 五是侧栏收起展开：资源区交给工作区自己的区域过渡，走完才换排法；减少动态效果时直接到位。

use crate::backend::services::repository::{
    SystemLogLocation, SystemLogRecord, SystemLogSource, TaskProgressSnapshot,
};
use crate::shell::host_events::HostMessage;
use crate::shell::player::{PlayerMessage, QueueItem};
use crate::shell::view_harness::ShellHarness;
use crate::shell::{
    FinderMessage, GapMessage, InspectMessage, ShellMessage, ShellPage, ShellViewModel,
    SidebarMessage, ThumbnailFrame,
};

fn scene(name: &str) -> ShellViewModel {
    crate::shell::acceptance_gap_models()
        .into_iter()
        .find(|(scene, _)| *scene == name)
        .unwrap_or_else(|| panic!("没有场景 {name}"))
        .1
}

/// 不改输入框所在内容的后台消息：日志广播、缩略图、任务进度、播放音量。
fn background_messages() -> Vec<ShellMessage> {
    vec![
        ShellMessage::Host(HostMessage::LogRecorded(SystemLogRecord {
            id: "log-1".into(),
            timestamp: "2026-10-09T08:00:00Z".into(),
            level: "info".into(),
            category: "repository".into(),
            action: "sync".into(),
            message: "后台同步完成".into(),
            source: SystemLogSource {
                kind: "host".into(),
                label: Some("MomoBako".into()),
                plugin_id: None,
                repo_id: None,
            },
            location: SystemLogLocation::default(),
            context: serde_json::json!({}),
        })),
        ShellMessage::ThumbnailPixels(vec![ThumbnailFrame {
            path: "cover.png".into(),
            natural_width: 2,
            natural_height: 2,
            width: 2,
            height: 2,
            rgba: vec![255; 16],
        }]),
        ShellMessage::TaskProgressLoaded(vec![TaskProgressSnapshot {
            task_id: "task-1".into(),
            protocol_id: "momobako.sync".into(),
            status: "running".into(),
            phase: Some("scanning".into()),
            label: Some("扫描文件".into()),
            current: Some(4),
            total: Some(10),
            percent: Some(40.0),
            error: None,
            updated_at: "now".into(),
        }]),
        ShellMessage::Player(PlayerMessage::SetVolume(0.5)),
    ]
}

/// 预编辑和节点都还在，焦点也没动。
fn assert_composing(
    harness: &ShellHarness,
    label: &str,
    id: nana_ui::runtime::StableNodeId,
    preedit: &str,
    after: &str,
) {
    assert_eq!(
        harness.input(label),
        id,
        "{after}后输入框 {label} 被换成了新节点"
    );
    assert_eq!(
        harness.preedit(id).as_deref(),
        Some(preedit),
        "{after}后输入框 {label} 的预编辑断了"
    );
    assert_eq!(
        harness.focused(),
        Some(id),
        "{after}后焦点离开了输入框 {label}"
    );
}

#[test]
fn title_bar_search_keeps_its_preedit_through_messages_and_frames() {
    let mut harness = ShellHarness::mount(scene("live-files-plain"));
    let search = harness.input("全局搜索");
    harness.focus(search);
    harness.compose("zhong");
    for message in background_messages() {
        harness.apply(message);
        harness.flush();
        assert_composing(&harness, "全局搜索", search, "zhong", "后台消息");
    }
    harness.apply(ShellMessage::Sidebar(SidebarMessage::Gap(
        GapMessage::OpenFolderCreate(String::new()),
    )));
    for _ in 0..12 {
        harness.frame();
        assert_composing(&harness, "全局搜索", search, "zhong", "动效帧");
    }
    assert!(
        harness.content_roots().0.is_none(),
        "组合中开对话框会抢走焦点，要等组合结束"
    );
    harness.commit("中");
    for message in harness.take_messages() {
        harness.apply(message);
    }
    harness.flush();
    assert_eq!(harness.input("全局搜索"), search);
    assert_eq!(harness.value(search), "中");
    assert_eq!(harness.model.inspect.search_ui.finder.text, "中");
    let dialog = harness.content_roots().0.expect("组合结束后对话框打开");
    let focused = harness.focused().expect("焦点");
    assert!(
        harness
            .document()
            .context()
            .world()
            .is_descendant_or_self(focused, dialog),
        "对话框打开后焦点在对话框里"
    );
}

/// 受控输入的回滚竞态：按键的消息还排在后台消息后面没归约时，同步不能把 ViewModel 里较旧的
/// 草稿写回搜索框，否则下一次刷新就把刚打的字冲掉。
#[test]
fn search_draft_survives_a_background_message_ahead_of_its_keystroke() {
    let mut harness = ShellHarness::mount(scene("live-files-plain"));
    let search = harness.input("全局搜索");
    harness.focus(search);
    harness.type_text("a");
    let queued = harness.take_messages();
    assert!(!queued.is_empty(), "打字没有发出消息");
    harness.apply(background_messages().remove(0));
    harness.flush();
    assert_eq!(harness.value(search), "a", "后台消息的同步把刚打的字回滚了");
    harness.type_text("b");
    harness.flush();
    assert_eq!(harness.value(search), "ab");
    let mut later = harness.take_messages();
    for message in queued.into_iter().chain(later.drain(..)) {
        harness.apply(message);
    }
    harness.flush();
    assert_eq!(harness.value(search), "ab");
    assert_eq!(harness.model.inspect.search_ui.finder.text, "ab");
}

/// 对话框常驻以后，组合中的输入框不再等重挂：后台消息、对话框自己的状态变化和动效帧都只改
/// 绑定的字段，输入框节点、预编辑和焦点一直不动；取消或提交后也还是同一个输入框。
#[test]
fn dialog_input_keeps_its_node_and_preedit_while_composing() {
    let mut harness = ShellHarness::mount(scene("folder-create-dialog"));
    let field = harness.input("文件夹名称");
    harness.focus(field);
    harness.compose("wenjian");
    let overlay = harness.content_roots().0.expect("对话框在浮层里");
    let surface = harness.keyed("dialog-surface").expect("对话框");
    for message in background_messages() {
        harness.apply(message);
        harness.flush();
        assert_composing(&harness, "文件夹名称", field, "wenjian", "后台消息");
    }
    harness.model.sidebar.folder_dialog.error = "名称已存在".into();
    harness.sync();
    harness.flush();
    assert_composing(&harness, "文件夹名称", field, "wenjian", "对话框出错");
    assert!(harness.find("名称已存在").is_some(), "错误没有原地显示出来");
    for _ in 0..12 {
        harness.frame();
        assert_composing(&harness, "文件夹名称", field, "wenjian", "动效帧");
    }
    assert_eq!(
        harness.content_roots().0,
        Some(overlay),
        "常驻对话框不该重挂"
    );
    assert_eq!(harness.keyed("dialog-surface"), Some(surface));

    // 输入法取消：没有新文字，输入框和焦点都还在原处。
    harness.cancel_composition();
    harness.frame();
    assert_eq!(harness.input("文件夹名称"), field);
    assert_eq!(harness.focused(), Some(field));
    harness.assert_same_as_fresh_mount();

    // 再组合一次并提交：文字进草稿，还是同一个输入框。
    harness.compose("wenjian");
    harness.commit("文件");
    for message in harness.take_messages() {
        harness.apply(message);
    }
    harness.flush();
    assert_eq!(harness.model.sidebar.folder_dialog.value, "文件");
    assert_eq!(harness.input("文件夹名称"), field);
    assert_eq!(harness.value(field), "文件");
    assert_eq!(harness.focused(), Some(field));
    assert_eq!(
        harness.content_roots().0,
        Some(overlay),
        "提交草稿不该重挂对话框"
    );
    harness.assert_same_as_fresh_mount();
}

/// 对话框打开：挂在自己的宿主下、由框架激活，开合动效归框架；壳层的动效帧不重挂浮层和主区，
/// 浮层根节点不换。
#[test]
fn dialog_opens_through_the_framework_and_frames_do_not_remount() {
    let mut harness = ShellHarness::mount(scene("live-files-plain"));
    harness.apply(ShellMessage::Sidebar(SidebarMessage::Gap(
        GapMessage::OpenFolderCreate(String::new()),
    )));
    harness.flush();
    let (overlay, primary) = harness.content_roots();
    let overlay = overlay.expect("对话框在浮层里");
    let host = harness.keyed("dialog-host").expect("对话框宿主");
    let dialog = harness.keyed("dialog-surface").expect("对话框");
    let active = |harness: &ShellHarness| {
        harness
            .document()
            .context()
            .world()
            .overlay_host(host)
            .and_then(|state| state.active)
    };
    assert_eq!(active(&harness), Some(dialog), "对话框应该是宿主激活的浮层");
    let remounts = harness.view_stats().remounts;
    for _ in 0..14 {
        harness.frame();
        assert_eq!(active(&harness), Some(dialog));
    }
    assert_eq!(harness.view_stats().remounts, remounts, "动效帧重挂了内容");
    assert_eq!(
        harness.content_roots(),
        (Some(overlay), primary),
        "动效帧换掉了内容根节点"
    );
    harness.assert_same_as_fresh_mount();
}

/// 播放推进：时间和进度逐帧走，播放条的节点不换，内容一次都不重挂；绑定只改变了的字段。
#[test]
fn playback_frames_only_touch_the_bound_bar_fields() {
    let dir = std::env::temp_dir().join(format!("momobako-nana-view-host-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("临时目录");
    let path = dir.join("tone.wav");
    std::fs::write(&path, pcm_wav(8_000, &[128u8; 24_000])).expect("写测试音频");
    let mut model = scene("playlist-open");
    model.player.repo_id = model.workspace.active_repo_id.clone();
    model.player.queue = vec![wav_item(&path)];
    model.reduce(ShellMessage::Player(PlayerMessage::PlayItem {
        item_id: "tone".into(),
    }));
    crate::shell::player::fulfill_loads(&mut model);
    assert_eq!(
        model.player.session.status, "playing",
        "测试音频没有开始播放"
    );
    let mut harness = ShellHarness::mount(model);
    let time = harness.node("0:00 / 0:03");
    let seek = nana_ui::runtime::Entity::<nana_ui::runtime::RangeField>::from_stable_id(
        harness.node("进度"),
    );
    let position = |harness: &ShellHarness| {
        harness
            .document()
            .context()
            .read(seek, |range| range.value)
            .expect("拖动条")
    };
    let remounts = harness.view_stats().remounts;
    let patched = ShellHarness::stats().nodes_patched;
    let mut positions = vec![position(&harness)];
    for _ in 0..70 {
        harness.frame();
        positions.push(position(&harness));
    }
    assert!(
        positions.windows(2).all(|pair| pair[0] < pair[1]),
        "拖动条位置应逐帧前进：{positions:?}"
    );
    let world = harness.document().context().world();
    assert_eq!(
        world.text(time),
        Some("0:01 / 0:03"),
        "播放一秒后时间没有跟着走"
    );
    assert_eq!(
        harness.view_stats().remounts,
        remounts,
        "播放推进重挂了内容"
    );
    assert!(harness.model.player.session.current_time_ms >= 1_000);
    assert!(
        ShellHarness::stats().nodes_patched > patched,
        "播放推进没有经绑定改字段"
    );
    harness.assert_same_as_fresh_mount();
    let _ = std::fs::remove_dir_all(dir);
}

/// 一串消息：搜索、筛选、对话框开合、侧栏收起展开、切到设置再回来。每步之后增量同步的文档
/// 和同一 ViewModel 新挂的一致，动效中间也一致。
#[test]
fn incremental_sync_matches_a_fresh_mount_step_by_step() {
    let mut harness = ShellHarness::mount(scene("live-files-plain"));
    let steps = [
        ShellMessage::Inspect(InspectMessage::SetQuery("封面".into())),
        ShellMessage::Inspect(InspectMessage::ToggleFilterBar),
        ShellMessage::Sidebar(SidebarMessage::Gap(GapMessage::OpenFolderCreate(
            String::new(),
        ))),
        ShellMessage::Sidebar(SidebarMessage::Gap(GapMessage::CloseFolderDialog)),
        ShellMessage::ToggleSidebar,
        ShellMessage::ToggleSidebar,
        ShellMessage::OpenSettings,
        ShellMessage::Sidebar(SidebarMessage::SelectShortcut(
            crate::shell::ShortcutId::All,
        )),
    ];
    for message in steps {
        harness.apply(message);
        harness.assert_same_as_fresh_mount();
        for _ in 0..3 {
            harness.frame();
        }
        harness.assert_same_as_fresh_mount();
        for _ in 0..20 {
            harness.frame();
        }
        harness.assert_same_as_fresh_mount();
    }
}

/// `mount_shell` 在同一线程上同时开着两份文档时，按标记认出各自的骨架：同步谁只改谁，
/// 文档里始终只有一棵壳层。
/// 文档语言是 `zh-CN`：测试 harness 和离屏验收文档（截图场景）都经 `ShellView::mount` 挂，
/// 和生产窗口一样，挂好的文字按简体中文排。
#[test]
fn every_mount_shapes_text_in_simplified_chinese() {
    let zh = nana_ui::runtime::LanguageTag::new("zh-CN");
    let language = |document: &nana_ui::runtime::RuntimeDocument| {
        let world = document.context().world();
        let label = world
            .project_accessibility_in_viewport(document.document())
            .into_iter()
            .find(|node| node.label.as_deref() == Some("默认资源库"))
            .expect("侧栏的仓库名")
            .id;
        world
            .computed_style(label)
            .and_then(|style| style.language.clone())
    };
    let harness = ShellHarness::mount(scene("live-files"));
    assert_eq!(language(harness.document()), zh, "harness 挂的壳层");
    let mut document = crate::acceptance_document_for_model(scene("live-files")).expect("验收文档");
    document
        .flush(
            nana_ui::runtime::LayoutViewport::new(1200.0, 800.0),
            &mut nana_ui::NanaTextShaper::default(),
        )
        .expect("布局");
    assert_eq!(language(&document), zh, "离屏验收和截图场景的壳层");
}

#[test]
fn mount_shell_tells_live_documents_apart() {
    let model = scene("live-files-plain");
    let mut first = crate::acceptance_document_for_model(model.clone()).expect("第一份文档");
    let second = crate::acceptance_document_for_model(model.clone()).expect("第二份文档");
    let mut changed = model.clone();
    changed.reduce(ShellMessage::Finder(FinderMessage::SetText("封面".into())));
    crate::shell::mount_shell(&mut first, &changed).expect("同步第一份");
    // 同步只写信号，搜索框的值在下一次刷新时落到节点上。
    first
        .flush(
            nana_ui::runtime::LayoutViewport::new(1200.0, 800.0),
            &mut nana_ui::NanaTextShaper::default(),
        )
        .expect("刷新第一份");
    let query = |document: &nana_ui::runtime::RuntimeDocument| {
        let world = document.context().world();
        world
            .project_accessibility_in_viewport(document.document())
            .into_iter()
            .find(|node| node.label.as_deref() == Some("全局搜索"))
            .and_then(|node| {
                world
                    .text_input(node.id)
                    .map(|input| input.value.to_string())
            })
            .expect("搜索框")
    };
    let shells = |document: &nana_ui::runtime::RuntimeDocument| {
        document
            .context()
            .world()
            .nodes_of_component(
                document.document(),
                crate::component_type::<nana_ui::runtime::AppShell>(),
            )
            .count()
    };
    assert_eq!(query(&first), "封面");
    assert_eq!(query(&second), "", "同步第一份文档改到了第二份");
    assert_eq!(
        (shells(&first), shells(&second)),
        (1, 1),
        "同步时又挂了一棵壳层"
    );
}

/// 8 kHz、8-bit 单声道 PCM。
fn pcm_wav(sample_rate: u32, data: &[u8]) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(b"fmt ");
    body.extend_from_slice(&16u32.to_le_bytes());
    body.extend_from_slice(&1u16.to_le_bytes());
    body.extend_from_slice(&1u16.to_le_bytes());
    body.extend_from_slice(&sample_rate.to_le_bytes());
    body.extend_from_slice(&sample_rate.to_le_bytes());
    body.extend_from_slice(&1u16.to_le_bytes());
    body.extend_from_slice(&8u16.to_le_bytes());
    body.extend_from_slice(b"data");
    body.extend_from_slice(&(data.len() as u32).to_le_bytes());
    body.extend_from_slice(data);
    let mut bytes = Vec::new();
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&((body.len() + 4) as u32).to_le_bytes());
    bytes.extend_from_slice(b"WAVE");
    bytes.extend_from_slice(&body);
    bytes
}

fn wav_item(path: &std::path::Path) -> QueueItem {
    QueueItem {
        id: "tone".into(),
        playlist_id: "pl".into(),
        asset_id: "asset-tone".into(),
        path: path.display().to_string(),
        filename: "tone.wav".into(),
        extension: "wav".into(),
        status: "ready".into(),
        status_reason: None,
        transient: false,
        player_type_id: "momobako.playlist.wav".into(),
        player_label: "WAV".into(),
        file_class: "audio".into(),
        thumbnail_path: None,
        is_virtual: false,
        local_absolute_path: None,
    }
}

/// 视图量到尺寸后发回的消息（播放条宽、文件列表宽）归约、同步以后就该停下：真窗口每帧都在量，
/// 停不下来就是每帧在重建。播放集页曾经按状态版本整页重挂，播放条一回报宽度就整页重来，再回报一次。
/// 每个验收场景挂好后三轮之内没有新的回报。
#[test]
fn size_feedback_settles_in_every_scene() {
    let pages = [
        ShellPage::Loading,
        ShellPage::EmptyRepository,
        ShellPage::Error,
        ShellPage::FileList,
        ShellPage::SelectedFile,
        ShellPage::Playlists,
        ShellPage::PluginSettings,
        ShellPage::TaskRunning,
        ShellPage::PlaybackRunning,
        ShellPage::TaskCancelling,
        ShellPage::Conflict,
        ShellPage::UnsavedEdit,
        ShellPage::Settings,
        ShellPage::SettingsError,
        ShellPage::Logs,
    ];
    // 一份视图模型很大，十几份按数组放在栈上会撑满测试线程的栈，逐份收进堆里。
    let mut scenes = pages
        .into_iter()
        .map(|page| (format!("{page:?}"), ShellViewModel::for_page(page)))
        .collect::<Vec<_>>();
    scenes.extend(
        crate::shell::acceptance_gap_models()
            .into_iter()
            .map(|(name, model)| (name.to_string(), model)),
    );
    for (name, model) in scenes {
        let mut harness = ShellHarness::mount(model);
        let mut rounds = 0;
        loop {
            let messages = harness.take_messages();
            if messages.is_empty() {
                break;
            }
            rounds += 1;
            assert!(rounds <= 3, "{name}：尺寸回报三轮还没停，视图在反复重建");
            for message in messages {
                harness.apply(message);
            }
            harness.flush();
        }
    }
}

/// 挂着的工作区的布局盒高度：AppShell 给 body 的补丁在时，是窗口高度减去标题栏。
fn workspace_height(harness: &ShellHarness) -> Option<f32> {
    let document = harness.document();
    let world = document.context().world();
    let node = world
        .nodes_of_component(
            document.document(),
            crate::component_type::<nana_ui::runtime::Workspace>(),
        )
        .find(|node| world.is_mounted(*node))?;
    world.layout_box(node).map(|bounds| bounds.height)
}

/// 工作区资源区这一刻的宽度和有没有在过渡。工作区停放在树外时为 `None`。
fn resources(harness: &ShellHarness) -> Option<(f32, bool)> {
    use nana_ui::RegionId;
    use nana_ui::runtime::{Entity, Workspace};
    let document = harness.document();
    let context = document.context();
    let node = context
        .world()
        .nodes_of_component(
            document.document(),
            crate::component_type::<nana_ui::runtime::Workspace>(),
        )
        .find(|node| context.world().is_mounted(*node))?;
    context
        .read(Entity::<Workspace>::from_stable_id(node), |workspace| {
            (
                workspace.model.region_extent(&RegionId::Resources),
                workspace.model.region_transitioning(&RegionId::Resources),
            )
        })
        .ok()
}

/// 收起侧栏：资源区在工作区里按 NanaUI 的区域过渡收到 0，过渡期间侧栏还在、要帧，走完才换成主区独占；
/// 展开时主区先回工作区，资源区再从 0 展开回原来的宽度。存下的侧栏宽度不跟着过渡变。
#[test]
fn collapsing_the_sidebar_plays_the_workspace_region_transition() {
    let mut harness = ShellHarness::mount(scene("live-files-plain"));
    let width = harness.model.workspace.sidebar_width;
    let (expanded, moving) = resources(&harness).expect("工作台里有工作区");
    assert!(!moving && expanded > 200.0, "{expanded}");

    harness.apply(ShellMessage::ToggleSidebar);
    harness.frame();
    harness.frame();
    let (shrinking, moving) = resources(&harness).expect("收起过渡中工作区还在");
    assert!(moving, "资源区交给工作区自己的过渡");
    assert!(shrinking > 0.0 && shrinking < expanded, "{shrinking}");
    assert!(
        harness.keyed("repository-switcher").is_some(),
        "走完以前侧栏还在"
    );
    assert_eq!(
        workspace_height(&harness),
        Some(800.0 - crate::shell::render::TITLE_BAR_PX),
        "过渡中工作区每帧重投影，AppShell 给 body 的布局补丁要补回"
    );
    assert!(
        matches!(harness.window.demand, nana_ui::FrameDemand::Continuous(_)),
        "过渡中要帧"
    );
    for _ in 0..30 {
        harness.frame();
    }
    assert!(
        resources(&harness).is_none(),
        "走完以后主区独占，工作区停放"
    );
    assert!(harness.keyed("repository-switcher").is_none());
    assert_eq!(
        harness.model.workspace.sidebar_width, width,
        "宽度不跟着过渡变"
    );
    harness.assert_same_as_fresh_mount();

    harness.apply(ShellMessage::ToggleSidebar);
    harness.frame();
    let (growing, moving) = resources(&harness).expect("展开时工作区先回来");
    assert!(moving && growing < expanded, "从 0 展开：{growing}");
    for _ in 0..30 {
        harness.frame();
    }
    assert_eq!(
        resources(&harness),
        Some((expanded, false)),
        "展开回原来的宽度"
    );
    assert_eq!(harness.model.workspace.sidebar_width, width);
    harness.assert_same_as_fresh_mount();
}

/// 减少动态效果（NanaUI 文档上下文的设置）时侧栏直接收起展开，不播过渡。
#[test]
fn reduced_motion_collapses_the_sidebar_at_once() {
    let mut harness = ShellHarness::mount(scene("live-files-plain"));
    harness
        .window
        .document
        .context_mut()
        .set_reduced_motion(true);
    harness.apply(ShellMessage::ToggleSidebar);
    harness.flush();
    assert!(resources(&harness).is_none(), "直接换成主区独占");
    harness.apply(ShellMessage::ToggleSidebar);
    harness.flush();
    let (extent, moving) = resources(&harness).expect("展开后工作区回来");
    assert!(!moving && extent > 200.0, "直接展开到原来的宽度：{extent}");
}
