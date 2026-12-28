//! 看图要认的输入：舞台上的滚轮和双击、小地图上的点按、指针动没动，以及左右方向键。视频画面和书页上的点按、
//! 双击和滚轮也在这里认。
//!
//! NanaUI 没有滚轮和双击的组件事件，所以在运行时路由完的输入里按指针底下的节点认。
//! 拖动画面用节点自己的 `PointerDragged`，见 `inspect_view/image_stage.rs`。

use nana_ui::runtime::{RuntimeDocument, StableNodeId};
use nana_ui::{InputPayload, KeyInput, PointerPhase, WheelUnit};

use super::{ImageViewMessage, StageLook, image_message};
use crate::shell::design_page::{self, DesignMessage, design_message};
use crate::shell::model_page::{ModelMessage, model_message};
use crate::shell::motion::{MotionMessage, motion_message};
use crate::shell::{
    ShellMessage, ShellViewModel, files_view, model_page, page_track, read_page, watch_page,
};

/// 舞台、舞台里能拖的画面和小地图的键。
pub(crate) const STAGE: &str = "image-stage";
pub(crate) const SURFACE: &str = "image-surface";
pub(crate) const MAP: &str = "image-map";

/// 每个路由完的输入：返回要派发的看图消息。
pub(crate) fn note_input(
    model: &mut ShellViewModel,
    document: &RuntimeDocument,
    payload: &InputPayload,
) -> Vec<ShellMessage> {
    if !files_view::preview_on_screen(model) {
        return Vec::new();
    }
    let message = match payload {
        InputPayload::Wheel(wheel) => {
            if read_page::shown(model) {
                // 页面上滚轮归整页，全屏时才翻页。
                if !model.image_view.full
                    || under(document, wheel.x, wheel.y, read_page::SURFACE).is_none()
                {
                    return Vec::new();
                }
                let pixels = wheel.unit == WheelUnit::Pixels;
                let turned = read_page::wheel(model, wheel.delta_y, pixels);
                return turned.into_iter().collect();
            }
            // 窄窗口里预览整页滚动，滚轮留给它，按着 Ctrl 才缩放。
            let scrolls_page = !model.image_view.full
                && model.viewport_width <= crate::shell::inspect_view::STACK_BREAKPOINT;
            if scrolls_page && !wheel.modifiers.control && !wheel.modifiers.meta {
                return Vec::new();
            }
            if model_page::shown(model) {
                let on = under(document, wheel.x, wheel.y, model_page::SURFACE);
                let zoomed = on.map(|(x, y, size)| ModelMessage::Wheel {
                    delta: wheel.delta_y,
                    pixels: wheel.unit == WheelUnit::Pixels,
                    x: x / size.0,
                    y: y / size.1,
                });
                return zoomed.map(model_message).into_iter().collect();
            }
            under(document, wheel.x, wheel.y, STAGE).map(|(x, y, _)| ImageViewMessage::Wheel {
                delta: wheel.delta_y,
                pixels: wheel.unit == WheelUnit::Pixels,
                x,
                y,
            })
        }
        InputPayload::Pointer(pointer) => {
            let pressed =
                pointer.phase == PointerPhase::Down && pointer.is_primary && pointer.button == 0;
            if watch_page::shown(model) || read_page::shown(model) {
                // 按着的时候（拖进度、拖音量）控制一直露着，指针出了画面也一样；松开再重新等。
                if matches!(pointer.phase, PointerPhase::Up | PointerPhase::Cancel)
                    && std::mem::take(&mut model.image_view.held)
                {
                    model.image_view.wake();
                    return vec![image_message(ImageViewMessage::Wake)];
                }
                // 点画面关掉音量浮层的那一下被浮层用掉，运行时没有记成按下，不开始也不暂停。
                let world = document.context().world();
                let landed = world.pointer_press(document.document(), pointer.pointer_id.0);
                let press = (pressed && landed.is_some()).then_some(pointer.click_count);
                return over_media(model, document, (pointer.x, pointer.y), pressed, press);
            }
            if model_page::shown(model) {
                // 连点两下回到刚打开时的样子。
                let twice = pressed && pointer.click_count == 2;
                let on = twice
                    .then(|| under(document, pointer.x, pointer.y, model_page::SURFACE))
                    .flatten();
                let home = on.map(|_| model_message(ModelMessage::Home));
                return home.into_iter().collect();
            }
            // 动图放着时，指针在画面上动一下，它的控制就露出来。
            let watched = model.image_view.full
                || model.motion.rolling() && under(document, pointer.x, pointer.y, STAGE).is_some();
            if watched && model.image_view.wake() {
                return vec![image_message(ImageViewMessage::Wake)];
            }
            if !pressed {
                return Vec::new();
            }
            let map = under(document, pointer.x, pointer.y, MAP).map(|(x, y, size)| {
                ImageViewMessage::Center {
                    x: x / size.0,
                    y: y / size.1,
                }
            });
            if map.is_none()
                && let Some((x, y, _)) = under(document, pointer.x, pointer.y, SURFACE)
            {
                if pointer.click_count == 2 {
                    return vec![image_message(ImageViewMessage::Toggle { x, y })];
                }
                return picked(model, x, y).into_iter().collect();
            }
            map
        }
        // 用键盘时控制也要看得见。
        InputPayload::Key(key) => {
            // 左右键是在翻页，控制不跟着闪出来。
            let turns = matches!(key.logical.0.as_ref(), "ArrowLeft" | "ArrowRight");
            let wakes = watch_page::shown(model) || read_page::shown(model) && !turns;
            (wakes && model.image_view.wake()).then_some(ImageViewMessage::Wake)
        }
        _ => None,
    };
    message.map(image_message).into_iter().collect()
}

/// 点了铺开的设计稿：`x`、`y` 相对舞台，换成整张上的比例。
fn picked(model: &ShellViewModel, x: f32, y: f32) -> Option<ShellMessage> {
    if !design_page::spread_out(model) {
        return None;
    }
    let area = StageLook::of(model, model.image_view.full).area?;
    Some(design_message(DesignMessage::Pick {
        x: (x - area.x) / area.width,
        y: (y - area.y) / area.height,
    }))
}

/// 指针在视频或书的画面上：控制露出来。视频点一下开始或暂停，连点两下进出全屏（第二下把第一下的暂停还回去）；
/// 书点左右两边翻页。
fn over_media(
    model: &mut ShellViewModel,
    document: &RuntimeDocument,
    (x, y): (f32, f32),
    down: bool,
    press: Option<u8>,
) -> Vec<ShellMessage> {
    let book = read_page::shown(model);
    let (stage, surface) = if book {
        (read_page::STAGE, read_page::SURFACE)
    } else {
        (watch_page::STAGE, watch_page::SURFACE)
    };
    if under(document, x, y, stage).is_none() {
        return Vec::new();
    }
    model.image_view.held |= down;
    let mut messages = Vec::new();
    if model.image_view.wake() {
        messages.push(image_message(ImageViewMessage::Wake));
    }
    let on = press.zip(under(document, x, y, surface));
    let Some((clicks, (at, _, size))) = on else {
        return messages;
    };
    if book {
        messages.extend(read_page::clicked(model, at < size.0 / 2.0));
        return messages;
    }
    messages.extend(page_track::toggle_now(model));
    if clicks == 2 {
        messages.push(image_message(if model.image_view.full {
            ImageViewMessage::LeaveFull
        } else {
            ImageViewMessage::EnterFull
        }));
    }
    messages
}

/// 指针底下的节点在键为 `key` 的节点里时，相对它的位置和它的宽高。
fn under(document: &RuntimeDocument, x: f32, y: f32, key: &str) -> Option<(f32, f32, (f32, f32))> {
    let context = document.context();
    let world = context.world();
    let named = |node: StableNodeId| {
        context
            .assembly_path(node)
            .is_some_and(|path| path.rsplit('/').next() == Some(key))
    };
    let mut current = world.hit_test(document.document(), x, y);
    while let Some(node) = current {
        if named(node) {
            let bounds = world.layout_box(node)?;
            let (x, y) = world.pointer_layout_position(node, x, y)?;
            let sized = bounds.width > 0.0 && bounds.height > 0.0;
            return sized.then_some((x - bounds.x, y - bounds.y, (bounds.width, bounds.height)));
        }
        current = world.parent_id(node);
    }
    None
}

/// 左右方向键切到前后的素材，看视频时后退、前进 5 秒，看书时翻页，动图停着时换一帧。按着修饰键时不算。
pub(crate) fn arrow_step(model: &ShellViewModel, key: &KeyInput) -> Option<ShellMessage> {
    let held = key.modifiers;
    if held.control || held.meta || held.alt || held.shift || !files_view::preview_on_screen(model)
    {
        return None;
    }
    let step = match key.logical.0.as_ref() {
        "ArrowLeft" => -1,
        "ArrowRight" => 1,
        _ => return None,
    };
    if watch_page::shown(model) {
        return page_track::skip(model, step);
    }
    if read_page::shown(model) {
        return read_page::arrow(model, step, key);
    }
    // 动图停着时一帧一帧看。
    if model.motion.paused() {
        return Some(motion_message(MotionMessage::Step(step)));
    }
    // 按住不放时，等上一个的详情回来再切下一个。
    if key.repeat && model.detail_asks.pending() {
        return None;
    }
    Some(image_message(ImageViewMessage::Step(step)))
}
