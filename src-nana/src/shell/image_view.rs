//! 看图：预览页里图片的缩放和拖动、同一列表里前后素材的切换，以及全屏。视频页和阅读页的全屏、控制的隐去也走这里。
//!
//! 换了素材、进出全屏都回到「适合窗口」。全屏是一层浮层（`OverlayKey::ImageFull`），同时让系统窗口全屏；
//! 切到不是图片的素材时退出全屏，交给它自己的预览页。
//! - `image_view/zoom.rs`：缩放和平移的算术；
//! - `image_view/neighbors.rs`：前后素材是哪些、当前是第几项；
//! - `image_view/input.rs`：滚轮、双击、小地图和方向键；
//! - `image_view/full.rs`：全屏的画法。预览页里的画法在 `inspect_view/image_stage.rs`。

use super::files::{FileContext, FilesMessage};
use super::inspect::PreviewKind;
use super::inspect::support::classify;
use super::{
    ShellMessage, ShellViewModel, design_page, files_view, font_page, launch_page, model_page,
    read_page, watch_page,
};

mod full;
mod input;
mod neighbors;
mod zoom;

pub(crate) use full::image_full;
pub(super) use full::{BACKDROP, cover, dark_colors, exit_pill, grab_focus, title_pill};
pub(crate) use input::{MAP, STAGE, SURFACE, arrow_step, note_input};
pub(super) use neighbors::{Badge, Neighbor, StripView};
pub(crate) use neighbors::{CELL_GAP_STEP, CELL_WIDTH};
pub(crate) use zoom::Inset;
pub(crate) use zoom::{Area, Extent};
use zoom::{Frame, Zoom};

/// 前后素材在两边露出多宽。
pub(crate) const PEEK: f32 = 52.0;
/// 露边最高多高，和占正文高度的多少。
const PEEK_MAX: f32 = 400.0;
const PEEK_SHARE: f32 = 0.47;
/// 预览页的正文四边留多少：两边放得下返回按钮和露出来的前后素材，下面放第几项。图片适合窗口时也照它留，
/// 全屏时顶到边。
pub(crate) const PAGE_INSET: Inset = Inset {
    x: 76.0,
    top: 36.0,
    bottom: 64.0,
};
/// 全屏看图或者放视频时，指针停这么久，控制隐去。
const IDLE_MS: u64 = 2_000;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ImageViewMessage {
    /// 舞台排版后的宽高。
    StageSized {
        full: bool,
        width: f32,
        height: f32,
    },
    /// 预览页正文那一栏有多高，两边露出来的前后素材照它定高。
    PageSized(f32),
    Enlarge,
    Shrink,
    Fit,
    Actual,
    /// 滚轮：`x`、`y` 相对舞台。
    Wheel {
        delta: f32,
        pixels: bool,
        x: f32,
        y: f32,
    },
    /// 双击：`x`、`y` 相对舞台。
    Toggle {
        x: f32,
        y: f32,
    },
    Pan {
        dx: f32,
        dy: f32,
    },
    /// 点小地图：图片上按比例的位置。
    Center {
        x: f32,
        y: f32,
    },
    /// 打开前面或后面第几个素材。
    Step(i32),
    EnterFull,
    LeaveFull,
    /// 动了指针，隐去的控制露出来。
    Wake,
    /// 画面上的单子（字幕和音轨、翻页方式）开了或关了。
    MenuToggled(bool),
}

pub(crate) fn image_message(message: ImageViewMessage) -> ShellMessage {
    ShellMessage::ImageView(message)
}

/// 全屏看的是什么。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Showing {
    #[default]
    Picture,
    Video,
    Book,
    Font,
    Model,
}

/// 看图的状态。舞台有两个：预览页里的和全屏的。
#[derive(Clone, Debug, Default)]
pub struct ImageViewState {
    full: bool,
    /// 全屏的是什么；进全屏时记下，切到另一种内容时退出。
    showing: Showing,
    zoom: Zoom,
    page_stage: Extent,
    full_stage: Extent,
    page_height: f32,
    /// 缩放是替哪个素材记的。
    path: Option<String>,
    /// 指针停了多久，只在控制会自己隐去时走。
    idle_ms: u64,
    /// 主键正按在视频或书的画面上。
    held: bool,
    /// 画面上的单子开着。
    menu: bool,
    /// 已经在列表有这么多行时续读过下一页；没读成时不反复读。
    paged_at: Option<usize>,
    /// 系统窗口现在是全屏。
    window_full: bool,
    /// 看图最后一次请求窗口进（真）或退（假）全屏，窗口还没报应验。
    window_asked: Option<bool>,
    /// 系统窗口是看图带进全屏的，退出时由它还原。
    owns_window: bool,
}

impl ImageViewState {
    pub(crate) fn is_full(&self) -> bool {
        self.full
    }

    /// 全屏的是什么。
    pub(crate) fn showing(&self) -> Showing {
        self.showing
    }

    /// 开或关画面上的单子，控制跟着露出来。
    pub(super) fn open_menu(&mut self, open: bool) {
        self.menu = open;
        self.idle_ms = 0;
    }

    /// 画面上的单子开着。
    pub(crate) fn menu_open(&self) -> bool {
        self.menu
    }

    /// 控制露着。
    pub(crate) fn controls_shown(&self) -> bool {
        self.idle_ms < IDLE_MS
    }

    /// 指针动了，重新等。返回控制是不是藏着、要露出来。
    fn wake(&mut self) -> bool {
        let hidden = !self.controls_shown();
        if !hidden {
            self.idle_ms = 0;
        }
        hidden
    }

    fn stage(&self, full: bool) -> Extent {
        if full {
            self.full_stage
        } else {
            self.page_stage
        }
    }
}

/// 控制会自己隐去：全屏看图，动图或视频正在放，或者书有页可看。暂停、读取、失败和开着单子时一直露着。
fn hides(model: &ShellViewModel) -> bool {
    let state = &model.image_view;
    let picture = state.full && state.showing == Showing::Picture;
    let busy = || watch_page::rolling(model) || read_page::turning(model) || model.motion.rolling();
    picture || !state.held && !state.menu && busy()
}

/// 控制露着。播放器停下时不等下一次归约收尾。
pub(crate) fn controls_visible(model: &ShellViewModel) -> bool {
    model.image_view.controls_shown() || !hides(model)
}

/// 时钟走 `step_ms`，返回控制是不是刚隐去。
pub(crate) fn tick(model: &mut ShellViewModel, step_ms: u64) -> bool {
    if !hides(model) {
        return false;
    }
    let state = &mut model.image_view;
    let shown = state.controls_shown();
    state.idle_ms = state.idle_ms.saturating_add(step_ms);
    shown && !state.controls_shown()
}

/// 控制还有多少毫秒隐去；已经隐去或者不会自己隐去时没有。
pub(crate) fn due_in(model: &ShellViewModel) -> Option<u64> {
    let state = &model.image_view;
    (state.controls_shown() && hides(model)).then(|| IDLE_MS - state.idle_ms)
}

/// 舞台、百分比和缩放要画的。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct StageLook {
    /// 图片画在舞台的哪一块；舞台还没排版时没有，先铺满舞台按比例放。
    pub area: Option<Area>,
    pub stage: Extent,
    pub draggable: bool,
    pub map: Option<(Extent, Area)>,
    /// 百分比；还不知道时没有。
    pub percent: Option<u32>,
    pub fits: bool,
    pub actual: bool,
    pub can_enlarge: bool,
    pub can_shrink: bool,
    /// 好几块画板铺在灰底上，百分比放在舞台的角上。
    pub spread: bool,
}

impl StageLook {
    /// `full` 是哪一个舞台。
    pub(crate) fn of(model: &ShellViewModel, full: bool) -> Self {
        let state = &model.image_view;
        let mut look = Self {
            stage: state.stage(full),
            fits: state.zoom.fits(),
            actual: state.zoom.actual(),
            ..Self::default()
        };
        if state.full != full || !showing_image(model) {
            return look;
        }
        let Some(frame) = frame(model) else {
            return look;
        };
        let zoom = state.zoom;
        look.area = Some(zoom.area(&frame));
        look.draggable = zoom.overflows(&frame);
        look.map = zoom.map(&frame);
        look.percent = Some((zoom.scale(&frame) * 100.0).round() as u32);
        look.can_enlarge = zoom.can_enlarge(&frame);
        look.can_shrink = zoom.can_shrink(&frame);
        look.spread = design_page::spread_out(model);
        look
    }
}

/// 正在预览的是图片：看文件的扩展名，换素材读详情的那一会儿也认得出。全屏看着的游戏截图也算。
pub(crate) fn showing_image(model: &ShellViewModel) -> bool {
    if launch_page::staged(model) {
        return true;
    }
    files_view::previewing(model)
        && model
            .inspect
            .open_path()
            .and_then(|path| path.rsplit_once('.'))
            .is_some_and(|(_, extension)| {
                classify(extension) == PreviewKind::Image
                    || read_page::declares(model, "designReader", extension, false)
            })
}

/// 原图的宽高；还没解出来时没有。
pub(crate) fn natural(model: &ShellViewModel) -> Option<(u32, u32)> {
    if !showing_image(model) {
        return None;
    }
    let pixels = model.inspect.preview_pixels.as_ref()?;
    Some(pixels.natural_size())
}

/// 图片和现在这个舞台。
fn frame(model: &ShellViewModel) -> Option<Frame> {
    let (width, height) = natural(model)?;
    let full = model.image_view.full;
    let inset = if full { Inset::default() } else { PAGE_INSET };
    Frame::new(
        [width as f32, height as f32],
        model.image_view.stage(full),
        inset,
    )
}

/// 归约一条看图消息。
pub(super) fn reduce(model: &mut ShellViewModel, message: ImageViewMessage) {
    match message {
        ImageViewMessage::StageSized {
            full,
            width,
            height,
        } => {
            // 藏起来的舞台量出来是 0，不是新尺寸。
            if width > 0.0 && height > 0.0 {
                let state = &mut model.image_view;
                let stage = if full {
                    &mut state.full_stage
                } else {
                    &mut state.page_stage
                };
                *stage = [width, height];
            }
        }
        ImageViewMessage::PageSized(height) => {
            if height > 0.0 {
                model.image_view.page_height = height;
            }
        }
        ImageViewMessage::Step(step) => open_neighbor(model, step),
        ImageViewMessage::EnterFull => enter_full(model),
        ImageViewMessage::LeaveFull => leave_full(model),
        ImageViewMessage::Wake => model.image_view.idle_ms = 0,
        ImageViewMessage::MenuToggled(open) => {
            if read_page::menu_toggled(model, open) {
                model.image_view.open_menu(open);
            }
        }
        ImageViewMessage::Fit => model.image_view.zoom = Zoom::default(),
        zooming => {
            let Some(frame) = frame(model) else {
                return;
            };
            // 连点两下：设计稿放大到点着的那块画板。
            let board = match zooming {
                ImageViewMessage::Toggle { x, y } if model.image_view.zoom.fits() => {
                    let area = model.image_view.zoom.area(&frame);
                    let at = ((x - area.x) / area.width, (y - area.y) / area.height);
                    design_page::board_under(model, at.0, at.1)
                }
                _ => None,
            };
            let zoom = &mut model.image_view.zoom;
            if let Some(board) = board {
                zoom.show(&frame, board);
                return;
            }
            match zooming {
                ImageViewMessage::Enlarge => zoom.step(&frame, true),
                ImageViewMessage::Shrink => zoom.step(&frame, false),
                ImageViewMessage::Actual => zoom.show_actual(&frame, None),
                ImageViewMessage::Wheel {
                    delta,
                    pixels,
                    x,
                    y,
                } => zoom.wheel(&frame, delta, pixels, [x, y]),
                ImageViewMessage::Toggle { x, y } => zoom.toggle(&frame, [x, y]),
                ImageViewMessage::Pan { dx, dy } => zoom.pan(&frame, dx, dy),
                ImageViewMessage::Center { x, y } => zoom.center_on(&frame, [x, y]),
                _ => unreachable!("别的消息前面已经处理"),
            }
        }
    }
}

/// 打开前后的素材，和双击那一行一样。
fn open_neighbor(model: &mut ShellViewModel, step: i32) {
    if launch_page::step(model, step) {
        return;
    }
    let Some(path) = neighbors::adjacent(model, step) else {
        return;
    };
    let next = super::files::reduce(model, FilesMessage::OpenRow(path));
    debug_assert!(next.is_none(), "打开文件没有后续消息");
}

fn enter_full(model: &mut ShellViewModel) {
    let showing = if watch_page::can_full(model) {
        Some(Showing::Video)
    } else if read_page::can_full(model) {
        Some(Showing::Book)
    } else if font_page::can_full(model) {
        Some(Showing::Font)
    } else if model_page::can_full(model) {
        Some(Showing::Model)
    } else if launch_page::can_full(model) && !launch_page::staged(model) {
        // 截图要先按原来的大小解，解好了由那一页再叫 [`show_picture`]。
        return launch_page::enter_full(model);
    } else {
        natural(model).map(|_| Showing::Picture)
    };
    let Some(showing) = showing.filter(|_| !model.image_view.full) else {
        eprintln!("Nana 没有可以全屏看的内容");
        return;
    };
    let state = &mut model.image_view;
    state.full = true;
    state.menu = false;
    state.showing = showing;
    state.zoom = Zoom::default();
    state.idle_ms = 0;
    // 窗口本来就是系统全屏时不动它，退出看图也不还原。
    if !state.window_asked.unwrap_or(state.window_full) {
        state.owns_window = true;
        state.window_asked = Some(true);
        model.input.queue_fullscreen(true);
    }
}

/// 舞台上换了一张截图：没在全屏时打开，已经全屏时只把缩放放回适合窗口。
pub(super) fn show_picture(model: &mut ShellViewModel) {
    if model.image_view.full {
        model.image_view.zoom = Zoom::default();
    } else {
        enter_full(model);
    }
}

/// 退出全屏，回到预览页。
pub(super) fn leave_full(model: &mut ShellViewModel) {
    let state = &mut model.image_view;
    if !state.full {
        return;
    }
    state.full = false;
    state.menu = false;
    state.zoom = Zoom::default();
    if std::mem::take(&mut state.owns_window) {
        state.window_asked = Some(false);
        model.input.queue_fullscreen(false);
    }
}

/// 窗口的全屏变了。全屏看图时系统把窗口退出全屏（窗口按钮、菜单），看图也跟着退出。
///
/// 有的平台过一会儿才生效：看图最后一次请求还没应验时，报来的是更早那次的结果，只记下，不当成用户退出。
pub(crate) fn note_window_full(model: &mut ShellViewModel, full: bool) {
    let state = &mut model.image_view;
    state.window_full = full;
    if let Some(asked) = state.window_asked {
        if asked == full {
            state.window_asked = None;
        }
        return;
    }
    if !full && state.full {
        state.owns_window = false;
        leave_full(model);
    }
}

/// 归约收尾：换了素材回到适合窗口；离开预览、切到另一种内容、读不出来时退出全屏；
/// 快看到列表末尾时续读下一页。
pub(super) fn settle(model: &mut ShellViewModel) {
    let previewing = files_view::previewing(model);
    let path = previewing
        .then(|| model.inspect.open_path().map(str::to_string))
        .flatten();
    if model.image_view.path != path {
        model.image_view.zoom = Zoom::default();
        model.image_view.path = path;
        model.image_view.menu = false;
    }
    let failed = matches!(model.inspect.body, super::inspect::PreviewBody::Failed(_));
    let fits = match model.image_view.showing {
        Showing::Picture => showing_image(model),
        Showing::Video => watch_page::shown(model),
        Showing::Book => read_page::shown(model),
        Showing::Font => font_page::shown(model),
        Showing::Model => model_page::shown(model),
    };
    if model.image_view.full && (failed || !fits) {
        leave_full(model);
    }
    if !watch_page::shown(model) && !read_page::shown(model) {
        model.image_view.held = false;
    }
    let menus = watch_page::switchable(model)
        || read_page::turning(model)
        || font_page::shown(model)
        || model_page::shown(model);
    if !menus {
        model.image_view.menu = false;
    }
    if !hides(model) {
        model.image_view.idle_ms = 0;
    }
    if !files_view::preview_on_screen(model) {
        model.image_view.paged_at = None;
    } else if let Some(rows) = neighbors::wants_more(model) {
        if model.image_view.paged_at != Some(rows) {
            model.image_view.paged_at = Some(rows);
            let context = FileContext::from_model(model);
            model.files.load_more(&context);
        }
    }
}

#[cfg(test)]
pub(super) mod tests;
