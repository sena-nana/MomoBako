//! 按场景名出 Nana 截图，供和对照图逐张比较。
//!
//! 只渲染 `NANA_SCENES` 点名的场景，比整套离屏验收快得多：
//!
//! ```text
//! NANA_SCENES=live-files,settings NANA_SIZES=1200x800,960x600 NANA_THEMES=light,dark \
//!   cargo test -p momobako-nana --test scene_shots -- --nocapture
//! ```
//!
//! 再给 `NANA_HOVER=x,y` 时，截图前把指针停在那里。
//!
//! 输出到 `src-nana/target/nana-scene-shots/<场景>-<主题>-<宽>x<高>.png`，旁边的
//! `.nodes.txt` 列出每个语义节点的角色、名称和布局盒，方便量尺寸。没给场景名时不出图。

use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use momobako_nana::appearance::{self, Appearance};
use momobako_nana::shell::{
    ShellMessage, ShellPage, ShellViewModel, acceptance_answer_books, acceptance_gap_models,
    mount_shell,
};
use momobako_nana::{AcceptanceModelHost, acceptance_document_for_model, acceptance_presented};
use nana_ui_devtools::agent::{AgentSession, RuntimeAgentSession, protocol::ThemeName};
use nana_ui_devtools::offscreen::{self, Size};

const PAGES: [(&str, ShellPage); 16] = [
    ("loading", ShellPage::Loading),
    ("empty-repository", ShellPage::EmptyRepository),
    ("error", ShellPage::Error),
    ("file-list", ShellPage::FileList),
    ("selected-file", ShellPage::SelectedFile),
    ("playlists", ShellPage::Playlists),
    ("plugin-settings", ShellPage::PluginSettings),
    ("task-running", ShellPage::TaskRunning),
    ("playback-running", ShellPage::PlaybackRunning),
    ("task-cancelling", ShellPage::TaskCancelling),
    ("conflict", ShellPage::Conflict),
    ("unsaved-edit", ShellPage::UnsavedEdit),
    ("settings", ShellPage::Settings),
    ("settings-error", ShellPage::SettingsError),
    ("keys", ShellPage::Keys),
    ("logs", ShellPage::Logs),
];

#[test]
fn renders_requested_scenes() {
    let Ok(requested) = std::env::var("NANA_SCENES") else {
        eprintln!("没有 NANA_SCENES，不出图");
        return;
    };
    assert!(offscreen::pixels_available(), "读不到离屏像素，不能出图");
    let sizes = list("NANA_SIZES", "1200x800");
    let themes = list("NANA_THEMES", "light");
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/nana-scene-shots");
    fs::create_dir_all(&dir).expect("截图目录");
    let catalog = catalog();
    for name in requested
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
    {
        let Some((_, model)) = catalog.iter().find(|(scene, _)| *scene == name) else {
            let known = catalog
                .iter()
                .map(|(scene, _)| *scene)
                .collect::<Vec<_>>()
                .join(", ");
            panic!("没有场景 {name}。可选：{known}");
        };
        for size in &sizes {
            let (width, height) = parse_size(size);
            for theme in &themes {
                let stem = format!("{name}-{theme}-{width}x{height}");
                shoot(model.clone(), width, height, theme_of(theme), &dir, &stem);
                println!("{}", dir.join(format!("{stem}.png")).display());
            }
        }
    }
}

fn catalog() -> Vec<(&'static str, ShellViewModel)> {
    let mut scenes = PAGES
        .iter()
        .map(|(name, page)| (*name, ShellViewModel::for_page(page.clone())))
        .collect::<Vec<_>>();
    scenes.extend(acceptance_gap_models());
    scenes
}

fn shoot(
    mut model: ShellViewModel,
    width: u32,
    height: u32,
    theme: ThemeName,
    dir: &std::path::Path,
    stem: &str,
) {
    let appearance = Appearance::for_mode(&model, mode_of(theme));
    model.set_viewport_width(width as f32);
    acceptance_answer_books(&mut model, theme == ThemeName::Dark);
    let document = acceptance_document_for_model(model.clone()).expect("文档");
    let mut session = RuntimeAgentSession::new(document, width, height).expect("会话");
    session.set_theme(theme).expect("主题");
    assert!(
        appearance::install(session.document_mut(), appearance).is_some(),
        "外观安装失败"
    );
    session.flush().expect("布局");
    if !settle_feedback(&mut session, &mut model, theme == ThemeName::Dark) {
        eprintln!("{stem}：尺寸回报四轮后还没停，视图可能在反复重建");
    }
    settle_motion(&mut session);
    if acceptance_presented(session.document_mut(), &model) {
        session.flush().expect("滚到位以后的布局");
    }
    if let Ok(point) = std::env::var("NANA_HOVER") {
        let (x, y) = point.split_once(',').expect("NANA_HOVER 写成 x,y");
        let (x, y) = (x.trim().parse(), y.trim().parse());
        session
            .hover_xy(x.expect("横坐标"), y.expect("纵坐标"))
            .expect("悬停");
        session.flush().expect("悬停后的布局");
    }
    let mut host = AcceptanceModelHost::default();
    let mut painter = offscreen::OffscreenSnapshots::new().expect("显卡");
    host.draw(&model, &painter.gpu, session.host_textures());
    write_png(
        &mut session,
        &mut painter,
        &dir.join(format!("{stem}.png")),
        Size::new(width, height),
    );
    let nodes = session
        .accessibility_dump()
        .into_iter()
        .map(|node| {
            let bounds = node.bounds;
            format!(
                "{:>4} {:<12} {:<28} x={:.0} y={:.0} w={:.0} h={:.0}",
                node.id,
                node.role,
                node.label.as_deref().unwrap_or("-"),
                bounds.x,
                bounds.y,
                bounds.width,
                bounds.height
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(dir.join(format!("{stem}.nodes.txt")), nodes).expect("节点清单");
    let _ = AgentSession::describe(&session);
}

/// 写出截图。别的进程同时占着显卡时偶尔读不回像素、写出空文件：重新布局再截，三次都空就失败，
/// 不让空图混进对照。
fn write_png(
    session: &mut RuntimeAgentSession,
    painter: &mut offscreen::OffscreenSnapshots,
    path: &std::path::Path,
    size: Size<u32>,
) {
    for attempt in 1..=3 {
        // 3D 模型的纹理只在画它的那台设备上有，所以整张图也用同一台画。
        let clear = session.clear_color();
        let scene = session.document_mut().scene().clone();
        let renderers = painter.default_gpu_renderers();
        let pixels = painter
            .paint_layers_scaled(
                &[(&scene, true)],
                size,
                1.0,
                clear,
                Some(session.host_textures()),
                Some(&renderers),
            )
            .expect("截图");
        offscreen::write_painter_png(path, size, &pixels).expect("写截图");
        if fs::metadata(path).is_ok_and(|meta| meta.len() > 0) {
            return;
        }
        eprintln!("{} 第 {attempt} 次截到空图，重截", path.display());
        session.flush().expect("重截前的布局");
    }
    panic!("{} 三次都截到空图", path.display());
}

/// 视图量到自己的尺寸后发给程序的消息（播放条宽、文件列表宽）在真窗口里下一帧就归约、重排；
/// 离屏会话没有程序循环，这里照样归约、同步几轮，截到的是稳定以后的画面。回报停下来时返回真。
fn settle_feedback(
    session: &mut RuntimeAgentSession,
    model: &mut ShellViewModel,
    dark: bool,
) -> bool {
    for _ in 0..4 {
        let queued = session.document_mut().context_mut().take_program_messages();
        if queued.is_empty() {
            return true;
        }
        for message in queued {
            model.reduce(*message.downcast::<ShellMessage>().expect("壳层消息"));
        }
        acceptance_answer_books(model, dark);
        mount_shell(session.document_mut(), model).expect("同步");
        session.flush().expect("回报后的布局");
    }
    session
        .document_mut()
        .context_mut()
        .take_program_messages()
        .is_empty()
}

/// 把对话框和弹层的进场动效走完再截图。离屏会话没有帧时钟，不推进就截到透明度为 0 的浮层。
fn settle_motion(session: &mut RuntimeAgentSession) {
    let context = session.document_mut().context_mut();
    for _ in 0..64 {
        let Some(deadline) = context.next_animation_deadline() else {
            break;
        };
        if deadline > Duration::from_secs(2) {
            break;
        }
        context.advance_animations(deadline);
    }
    session.flush().expect("动效走完后的布局");
}

fn list(key: &str, default: &str) -> Vec<String> {
    std::env::var(key)
        .unwrap_or_else(|_| default.to_string())
        .split(',')
        .map(|item| item.trim().to_string())
        .filter(|item| !item.is_empty())
        .collect()
}

fn parse_size(size: &str) -> (u32, u32) {
    let (width, height) = size
        .split_once('x')
        .unwrap_or_else(|| panic!("尺寸写成 宽x高：{size}"));
    (width.parse().expect("宽"), height.parse().expect("高"))
}

fn mode_of(theme: ThemeName) -> nana_ui::theme::ThemeAppearance {
    match theme {
        ThemeName::Light => nana_ui::theme::ThemeAppearance::Light,
        ThemeName::Dark => nana_ui::theme::ThemeAppearance::Dark,
    }
}

fn theme_of(name: &str) -> ThemeName {
    match name {
        "dark" => ThemeName::Dark,
        "light" => ThemeName::Light,
        other => panic!("主题只能是 light 或 dark：{other}"),
    }
}
