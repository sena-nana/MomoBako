//! 波形什么时候读、读回来归谁。

use std::sync::atomic::Ordering;

use super::WaveMessage;
use crate::shell::acceptance_gap_models;
use crate::shell::group_list::{GroupMessage, group_message};
use crate::shell::{ShellMessage, ShellViewModel};

fn work() -> ShellViewModel {
    let (_, mut model) = acceptance_gap_models()
        .into_iter()
        .find(|(name, _)| *name == "live-asmr")
        .expect("场景");
    model.waveform = Default::default();
    // 随便归约一条消息，收尾时发现还没读过。
    model.reduce(group_message(GroupMessage::Open("没有".into())));
    model
}

/// 打开一轨读一次；读回来以后画得出，再归约不重读。
#[test]
fn a_track_is_read_once() {
    let mut model = work();
    let request = model.waveform.take_request().expect("读这一轨");
    assert!(model.waveform.current().is_none());
    model.reduce(ShellMessage::Waveform(WaveMessage::Loaded {
        target: request.target,
        result: Ok(Some(vec![1, 2, 3])),
    }));
    assert_eq!(model.waveform.current().as_deref(), Some(&[1, 2, 3][..]));
    model.reduce(group_message(GroupMessage::Open("没有".into())));
    assert!(model.waveform.take_request().is_none());
}

/// 离开预览页停掉还没读完的；读失败只是没有波形。
#[test]
fn leaving_the_page_cancels_the_read() {
    let mut model = work();
    let request = model.waveform.take_request().expect("读这一轨");
    model.reduce(ShellMessage::Files(crate::shell::FilesMessage::ExitPreview));
    assert!(request.cancel.load(Ordering::Relaxed));

    let mut model = work();
    let request = model.waveform.take_request().expect("读这一轨");
    model.reduce(ShellMessage::Waveform(WaveMessage::Loaded {
        target: request.target,
        result: Err("坏了".into()),
    }));
    assert!(model.waveform.current().is_none());
}
