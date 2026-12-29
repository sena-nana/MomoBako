//! 合集和手动次序的截图：合集页、三种拖放的提示、右键菜单、放进合集和换图标的弹层，浅深两种主题各一张。
//!
//! 离屏环境没有缩略图纹理，图片画占位底色和图标。截图留在 `target/nana-live-visual/coll-*.png`；
//! 断言查画板定下的几处位置：里面的合集并排、图标在标题左边、弹层贴着打开它的字、提示不出窗口。

use std::path::PathBuf;
use std::time::Duration;

use momobako_nana::acceptance_document_at_width;
use momobako_nana::appearance::{self, Appearance};
use momobako_nana::shell::{ShellViewModel, acceptance_gap_models};
use nana_ui::theme::ThemeAppearance;
use nana_ui_devtools::agent::{AgentSession, RuntimeAgentSession, protocol::ThemeName};
use nana_ui_devtools::offscreen;

const WIDTH: u32 = 1440;
const HEIGHT: u32 = 900;
const SCENES: [&str; 7] = [
    "coll-page",
    "coll-put",
    "coll-many",
    "coll-in",
    "coll-sort",
    "coll-new",
    "coll-folder",
];

/// 一块的左、上、右、下。
type Edges = (f32, f32, f32, f32);

#[test]
fn collections_look_like_the_boards_in_both_themes() {
    assert!(offscreen::pixels_available(), "读不到像素，不能当作通过");
    let models = acceptance_gap_models();
    for scene in SCENES {
        let model = models.iter().find(|(name, _)| *name == scene);
        let (_, model) = model.unwrap_or_else(|| panic!("没有场景 {scene}"));
        for (theme, mode) in [
            (ThemeName::Light, ThemeAppearance::Light),
            (ThemeName::Dark, ThemeAppearance::Dark),
        ] {
            let document = acceptance_document_at_width(model.clone(), WIDTH as f32).expect("文档");
            let mut session = RuntimeAgentSession::new(document, WIDTH, HEIGHT).expect("会话");
            session.set_theme(theme).expect("主题");
            let look = Appearance::for_mode(&ShellViewModel::default(), mode);
            assert!(
                appearance::install(session.document_mut(), look).is_some(),
                "外观安装失败"
            );
            session.flush().expect("排版");
            settle_motion(&mut session);
            let name = format!("{scene}-{theme:?}.png");
            session
                .screenshot_png(directory().join(name))
                .expect("截图");
            check(scene, &session);
        }
    }
}

fn check(scene: &str, session: &RuntimeAgentSession) {
    let nodes = session.accessibility_dump();
    let find = |label: &str| -> Edges {
        let node = nodes
            .iter()
            .find(|node| node.label.as_deref() == Some(label) && node.bounds.width > 0.0);
        let node = node.unwrap_or_else(|| panic!("{scene} 没有画出「{label}」"));
        let at = &node.bounds;
        (at.x, at.y, at.x + at.width, at.y + at.height)
    };
    let below = |label: &str, above: &str| {
        let (top, bottom) = (find(label).1, find(above).3);
        assert!(
            (0.0..60.0).contains(&(top - bottom)),
            "{scene} 「{label}」应当紧接在「{above}」下面：{top} {bottom}"
        );
    };
    let tip = |label: &str| {
        let at = find(label);
        let inside = at.0 > 0.0 && at.1 > 0.0 && at.2 < WIDTH as f32 && at.3 < HEIGHT as f32;
        assert!(inside, "{scene} 提示出了窗口：{at:?}");
    };
    match scene {
        "coll-page" => {
            let (color, layout) = (find("配色，18 项"), find("排版，11 项"));
            assert_eq!(color.1, layout.1, "里面的合集排成一排");
            assert!(color.2 < layout.0, "两张不挨在一起：{color:?} {layout:?}");
            assert!(color.2 - color.0 < 240.0, "宽窄看内容：{color:?}");
        }
        "coll-put" => tip("放进「投稿候选」，文件还在原来的文件夹"),
        "coll-sort" => tip("排到「午夜航线」前面，以后按你排的顺序"),
        "coll-many" => {
            let (share, put) = (find("1/3"), find("放进合集"));
            assert!(share.2 < put.0, "接在小片后面：{share:?} {put:?}");
            assert!((share.1 - put.1).abs() < 8.0, "{share:?} {put:?}");
        }
        "coll-in" => below("找合集", "再放进一个"),
        "coll-new" => {
            below("里面 9 项的文件不动", "删掉这个合集");
            let (mark, name) = (find("换图标和颜色"), find("合集名字"));
            assert!(mark.2 <= name.0, "图标在名字左边：{mark:?} {name:?}");
        }
        "coll-folder" => {
            below("图标 太阳", "换图标和颜色");
            let (mark, note) = (find("换图标和颜色"), find("文件夹说明"));
            assert!(mark.2 <= note.0, "图标在说明左边：{mark:?} {note:?}");
        }
        other => panic!("没写 {other} 要查什么"),
    }
}

/// 把弹层的进场动效走完再截图。离屏会话没有帧时钟，不推进就截到透明度为 0 的弹层。
fn settle_motion(session: &mut RuntimeAgentSession) {
    let context = session.document_mut().context_mut();
    for _ in 0..64 {
        let deadline = context.next_animation_deadline();
        let Some(deadline) = deadline.filter(|at| *at <= Duration::from_secs(2)) else {
            break;
        };
        context.advance_animations(deadline);
    }
    session.flush().expect("动效走完后的布局");
}

fn directory() -> PathBuf {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/nana-live-visual");
    std::fs::create_dir_all(&path).expect("截图目录");
    path
}
