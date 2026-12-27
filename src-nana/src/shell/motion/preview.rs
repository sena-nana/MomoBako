//! 测试和验收场景用的动图：帧直接给，不开解码线程。

use super::session::Frame;
use super::{MotionMessage, motion_message};
use crate::backend::services::image_codec::AnimationInfo;
use crate::shell::ShellViewModel;

/// 把归约刚要开的那一段填上：`frames` 是每帧多久和像素，`plays` 是放几遍。
pub(in crate::shell) fn fill_viewer(
    model: &mut ShellViewModel,
    (width, height): (u32, u32),
    frames: Vec<(u32, Vec<u8>)>,
    plays: Option<u32>,
) {
    let open = model.motion.take_opens().pop().expect("要开一段动图");
    let info = AnimationInfo {
        frames: frames.len(),
        width,
        height,
        delays: frames.iter().map(|(delay, _)| *delay).collect(),
        plays,
    };
    let frames = frames
        .into_iter()
        .map(|(delay_ms, rgba)| Frame {
            delay_ms,
            width,
            height,
            rgba,
        })
        .collect();
    open.shared.fill(frames);
    model.reduce(motion_message(MotionMessage::Opened {
        id: open.shared.id,
        info: Some(info),
    }));
}

/// 走到第几帧，照原来的样子接着放。
pub(in crate::shell) fn show(model: &mut ShellViewModel, index: usize) {
    model.reduce(motion_message(MotionMessage::Scrub(index)));
    model.reduce(motion_message(MotionMessage::Release));
}
