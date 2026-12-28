//! 音频作品页里正在放的那一轨的波形：离开预览页就不算了，算过的留着，换回来不用重算。
//!
//! 归约收尾时 [`settle`] 看现在该画谁的波形；算在后台任务里（`dispatch/waveform.rs`）。没算好或算不出来时
//! 作品页画一条普通的进度线。在线条目要先准备播放源才有本地文件，不为画波形再准备一次。

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use super::ShellViewModel;

/// 一条波形留多少格，比最宽时画的竖条多一点。
pub(crate) const BUCKETS: usize = 200;
/// 最多留几条算过的波形。
const KEPT: usize = 64;

/// 哪个文件的波形。文件改过以后是另一条。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WaveTarget {
    pub repo_id: String,
    pub path: String,
    modified_at: String,
}

/// 要后台去算的一条。`cancel` 变真时不用再算。
#[derive(Clone, Debug)]
pub(crate) struct WaveRequest {
    pub target: WaveTarget,
    pub cancel: Arc<AtomicBool>,
}

#[derive(Clone, Debug)]
pub enum WaveMessage {
    /// 算完了。中途取消时没有值。
    Loaded {
        target: WaveTarget,
        result: Result<Option<Vec<u8>>, String>,
    },
}

/// 波形的状态。
#[derive(Clone, Debug, Default)]
pub struct WaveformState {
    asked: Option<WaveRequest>,
    request: Option<WaveRequest>,
    known: Vec<(WaveTarget, Arc<[u8]>)>,
}

impl WaveformState {
    pub(crate) fn take_request(&mut self) -> Option<WaveRequest> {
        self.request.take()
    }

    /// 现在要画的那一条，还没有时为空。
    pub(super) fn current(&self) -> Option<Arc<[u8]>> {
        self.find(&self.asked.as_ref()?.target)
    }

    fn find(&self, target: &WaveTarget) -> Option<Arc<[u8]>> {
        self.known
            .iter()
            .find(|(known, _)| known == target)
            .map(|(_, peaks)| peaks.clone())
    }
}

/// 归约收尾：该画的换了就停下上一条，没算过的排一次。
pub(super) fn settle(model: &mut ShellViewModel) {
    // 文件变更进行中不开着文件读：Windows 上会挡住改名和移动。已经算好的照画。
    let target =
        target(model).filter(|item| !model.files.mutating || model.waveform.find(item).is_some());
    let state = &mut model.waveform;
    if state.asked.as_ref().map(|asked| &asked.target) == target.as_ref() {
        return;
    }
    if let Some(old) = state.asked.take() {
        old.cancel.store(true, Ordering::Relaxed);
    }
    state.request = None;
    let Some(target) = target else {
        return;
    };
    let known = state.find(&target).is_some();
    let request = WaveRequest {
        target,
        cancel: Arc::default(),
    };
    state.request = (!known).then(|| request.clone());
    state.asked = Some(request);
}

/// 作品页上已经读好、能放的本地音频。
fn target(model: &ShellViewModel) -> Option<WaveTarget> {
    let inspect = &model.inspect;
    if !super::work_page::shown(model) || inspect.is_virtual() {
        return None;
    }
    inspect
        .media_session()
        .filter(|session| session.status != "failed")?;
    Some(WaveTarget {
        repo_id: inspect.current_repo_id()?.to_string(),
        path: inspect.target_path.clone()?,
        modified_at: inspect.facts.modified_at.clone(),
    })
}

pub(super) fn reduce(model: &mut ShellViewModel, message: WaveMessage) {
    let WaveMessage::Loaded { target, result } = message;
    match result {
        Ok(Some(peaks)) => {
            let state = &mut model.waveform;
            state.known.retain(|(known, _)| *known != target);
            if state.known.len() >= KEPT {
                state.known.remove(0);
            }
            state.known.push((target, peaks.into()));
        }
        Ok(None) => {}
        Err(error) => eprintln!("Nana 画不出波形，改画进度线：{}：{error}", target.path),
    }
}

#[cfg(test)]
mod tests;
