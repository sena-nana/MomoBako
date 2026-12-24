//! 播放进度：什么时候记、记什么，以及打开文件时从哪里接着放。
//!
//! 视频和所有音频都记，写进仓库的进度表（`record_progress`），不写元数据，也不进修改历史。预览页、播放条和播放集
//! 共用一个当前项，所以离开预览页、在播放条里接着放时照样记。在线条目有素材编号，也一样。
//! 节流：播放中每过 5 秒进度或 15 秒才写；暂停且进度大于 0、自然结束必写；到 95% 或结束算完成。
//! 写入失败只记日志，不打断播放，下一次到点再写。验收场景是停住的画面，不在这里写。
//!
//! 读回来的进度落到三处：「继续」列表（`continue_list.rs`）、正在看的素材详情和文件列表的行。

use std::collections::{BTreeMap, BTreeSet};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::backend::services::repository::{AssetProgress, ProgressRecordRequest};

use super::ShellViewModel;
use super::continue_list::ProgressEffect;
use super::inspect::{PreviewKind, support::classify};
use super::player::{ClockStep, PlayerMessage, PlayerState};

/// 进度表里「看到一半」和「看完了」两种状态。
pub(crate) const IN_PROGRESS: &str = "inProgress";
pub(crate) const FINISHED: &str = "finished";
/// 播放时会变的元数据字段，含旧数据留下的几个。它们隔几秒就变一次，不算素材内容变了。
pub(crate) const PROGRESS_KEYS: [&str; 8] = [
    "progressStatus",
    "progressPercent",
    "lastOpenedAt",
    "listeningProgress",
    "listeningStatus",
    "lastListenedAt",
    "trackDurationMs",
    "trackPositionMs",
];
/// 到这个百分比就算完成，和后端一样。
const FINISHED_PERCENT: f64 = 95.0;
/// 离结尾不到这么多毫秒时不接着放：接上去马上就结束。
const TAIL_MS: u64 = 1_000;

/// 素材的键：仓库编号和素材编号。
type AssetKey = (String, String);

/// 写入的节流记号和在途的写入。同一个素材同一时刻只有一次写入在路上，后来的等它回来再发，
/// 只留最新的一笔，免得两个任务线程先后颠倒、旧位置盖掉新位置。
#[derive(Clone, Debug, Default)]
pub(crate) struct Gate {
    marks: BTreeMap<AssetKey, Mark>,
    sending: BTreeSet<AssetKey>,
    waiting: BTreeMap<AssetKey, ProgressRecordRequest>,
}

impl Gate {
    /// 清掉这些素材等着发的写入：刚标为已完成或清掉进度，旧位置不再写回去。
    pub(super) fn forget(&mut self, repo_id: &str, asset_ids: &[String]) {
        for asset_id in asset_ids {
            let key = (repo_id.to_string(), asset_id.clone());
            self.waiting.remove(&key);
            self.marks.remove(&key);
        }
    }
}

/// 上一笔写入的时刻和播放到的秒数。
#[derive(Clone, Copy, Debug)]
struct Mark {
    saved_at_ms: u64,
    saved_second: i64,
}

/// 播放器这一刻的条目。时钟往前走以后当前项可能已经换成下一首，结束事件仍用这一份。
#[derive(Clone, Debug)]
pub(crate) struct PlayingClip {
    pub playing: bool,
    pub repo_id: String,
    pub path: String,
    pub asset_id: String,
    pub current_ms: u64,
    pub duration_ms: u64,
}

/// 抄下当前项。没有当前项时路径和素材编号是空的，不会被记下。
pub(crate) fn playing_clip(player: &PlayerState) -> PlayingClip {
    let item = player.current_item();
    PlayingClip {
        playing: player.clock_running(),
        repo_id: player.repo_id.clone().unwrap_or_default(),
        path: item.map(|item| item.path.clone()).unwrap_or_default(),
        asset_id: item.map(|item| item.asset_id.clone()).unwrap_or_default(),
        current_ms: player.session.current_time_ms,
        duration_ms: player.session.duration_ms.unwrap_or(0),
    }
}

/// 用户从播放中按了暂停。自然结束走 [`on_clock`]，不在这里再记一次。
pub(crate) fn on_pause(model: &mut ShellViewModel, clip: PlayingClip) {
    write(model, Moment::Pause, &clip, clip.current_ms);
}

/// 播放时钟拨完以后。往前走是播放推进；这一首到头是结束，用拨动前的那一条。
pub(crate) fn on_clock(model: &mut ShellViewModel, before: &PlayingClip, step: ClockStep) {
    match step {
        ClockStep::Progressed => {
            let current_ms = model.player.session.current_time_ms;
            write(model, Moment::TimeUpdate, before, current_ms);
        }
        ClockStep::Ended => write(model, Moment::Ended, before, before.duration_ms),
        // 坏文件停在哪就记到哪，不算放完。
        ClockStep::Failed => {
            let current_ms = model.player.session.current_time_ms;
            write(model, Moment::Pause, before, current_ms);
        }
        ClockStep::Changed | ClockStep::Idle => {}
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Moment {
    TimeUpdate,
    Pause,
    Ended,
}

/// 到点了就排一次写入。只记本机认得的音视频；图片幻灯片也走同一个时钟，不记。
fn write(model: &mut ShellViewModel, moment: Moment, clip: &PlayingClip, current_ms: u64) {
    if model.acceptance_scene || !recordable(clip) {
        return;
    }
    let now_ms = unix_now_ms();
    let key = (clip.repo_id.clone(), clip.asset_id.clone());
    let previous = model.progress_gate.marks.get(&key).copied();
    if !should_persist(moment, current_ms, clip.duration_ms, previous, now_ms) {
        return;
    }
    model.progress_gate.marks.insert(
        key.clone(),
        Mark {
            saved_at_ms: now_ms,
            saved_second: (current_ms / 1000) as i64,
        },
    );
    let request = record_request(moment, clip, current_ms);
    if model.progress_gate.sending.contains(&key) {
        model.progress_gate.waiting.insert(key, request);
        return;
    }
    model.progress_gate.sending.insert(key);
    model.continues.push_effect(ProgressEffect::Record(request));
}

fn recordable(clip: &PlayingClip) -> bool {
    !clip.repo_id.is_empty() && !clip.asset_id.is_empty() && is_media_path(&clip.path)
}

/// 路径的扩展名是不是音视频，按预览的扩展名表认。
fn is_media_path(path: &str) -> bool {
    path.rsplit_once('.')
        .is_some_and(|(_, extension)| matches!(classify(extension), PreviewKind::Media))
}

fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// 要不要把这一拍写下来。`previous` 是上一笔写入的记号。
fn should_persist(
    moment: Moment,
    current_ms: u64,
    duration_ms: u64,
    previous: Option<Mark>,
    now_ms: u64,
) -> bool {
    match moment {
        Moment::Ended => return true,
        Moment::Pause => return current_ms > 0,
        Moment::TimeUpdate => {}
    }
    if duration_ms == 0 || current_ms == 0 {
        return false;
    }
    let current_second = (current_ms / 1000) as i64;
    match previous {
        None => true,
        Some(mark) => {
            now_ms.saturating_sub(mark.saved_at_ms) >= 15_000
                || (current_second - mark.saved_second).abs() >= 5
        }
    }
}

/// 一笔写入：百分比四舍五入到整数，不到半个百分点的是 0，只点开听了一下的长文件不会进「继续」。
fn record_request(moment: Moment, clip: &PlayingClip, current_ms: u64) -> ProgressRecordRequest {
    let percent = if clip.duration_ms > 0 {
        ((current_ms as f64 / clip.duration_ms as f64) * 100.0)
            .round()
            .clamp(0.0, 100.0)
    } else {
        0.0
    };
    let finished = moment == Moment::Ended || percent >= FINISHED_PERCENT;
    let duration_ms = (clip.duration_ms > 0).then_some(clip.duration_ms);
    ProgressRecordRequest {
        repo_id: clip.repo_id.clone(),
        asset_id: clip.asset_id.clone(),
        percent: if finished { 100.0 } else { percent },
        position_ms: if finished {
            duration_ms.or(Some(current_ms))
        } else {
            Some(current_ms)
        },
        duration_ms,
        position_label: None,
        finished,
    }
}

/// 一次写入回来了：成功落到界面上，失败只记日志；等着的下一笔接着发。
pub(super) fn recorded(
    model: &mut ShellViewModel,
    repo_id: &str,
    asset_id: &str,
    result: Result<AssetProgress, String>,
) {
    let key = (repo_id.to_string(), asset_id.to_string());
    model.progress_gate.sending.remove(&key);
    if let Some(request) = model.progress_gate.waiting.remove(&key) {
        model.progress_gate.sending.insert(key);
        model.continues.push_effect(ProgressEffect::Record(request));
    }
    match result {
        Ok(progress) => land(model, repo_id, asset_id, Some(&progress)),
        Err(error) => eprintln!("Nana 播放进度没有写入：{asset_id}：{error}"),
    }
}

/// 把一个素材的新进度落到界面上：「继续」列表、正在看的素材和文件列表的行。`None` 是进度已经清掉。
pub(super) fn land(
    model: &mut ShellViewModel,
    repo_id: &str,
    asset_id: &str,
    progress: Option<&AssetProgress>,
) {
    if model.workspace.active_repo_id.as_deref() != Some(repo_id) {
        return;
    }
    model.note_continue_progress(asset_id, progress);
    if model.inspect.current_asset_id() == Some(asset_id) {
        model.inspect.progress = progress.cloned();
    }
    let files = &mut model.files;
    for row in files
        .rows
        .iter_mut()
        .chain(files.virtual_rows.iter_mut())
        .chain(files.category_rows.iter_mut())
        .filter(|row| row.asset_id.as_deref() == Some(asset_id))
    {
        overlay(&mut row.metadata, progress);
    }
}

/// 把进度叠到一行的元数据上，键和后端叠的一样。清掉进度时把这几个键和旧的收听进度一起去掉。
pub(super) fn overlay(metadata: &mut BTreeMap<String, Value>, progress: Option<&AssetProgress>) {
    let Some(progress) = progress else {
        for key in ["progressStatus", "progressPercent", "lastOpenedAt"] {
            metadata.remove(key);
        }
        if metadata.contains_key("listeningProgress") {
            for key in ["listeningStatus", "listeningProgress", "lastListenedAt"] {
                metadata.remove(key);
            }
        }
        return;
    };
    let percent = json!(progress.percent.round());
    metadata.insert("progressStatus".into(), progress.status.clone().into());
    metadata.insert("progressPercent".into(), percent);
    metadata.insert(
        "lastOpenedAt".into(),
        progress.last_opened_at.clone().into(),
    );
}

/// 收听状态的原文：进度表里有就用它换算，没有时用元数据里的 `listeningStatus`（旧数据，或者自己标的「稍后再听」）。
/// 都没有时是空串。
pub(super) fn listening_status(metadata: &BTreeMap<String, Value>) -> String {
    let text = |key: &str| metadata.get(key).and_then(Value::as_str).unwrap_or("");
    match text("progressStatus") {
        IN_PROGRESS => "listening",
        FINISHED => "listened",
        _ => text("listeningStatus"),
    }
    .to_string()
}

/// ASMR 作品信息里的收听几行优先用进度表的值。`shown` 是已经画成文字的元数据。
pub(super) fn fill_listening(
    shown: &mut BTreeMap<String, String>,
    progress: Option<&AssetProgress>,
) {
    let Some(progress) = progress else {
        return;
    };
    let status = if progress.status == FINISHED {
        "listened"
    } else {
        "listening"
    };
    shown.insert("listeningStatus".into(), status.into());
    shown.insert(
        "listeningProgress".into(),
        progress.percent.round().to_string(),
    );
    shown.insert("lastListenedAt".into(), progress.last_opened_at.clone());
    if let Some(duration_ms) = progress.duration_ms {
        shown.insert("trackDurationMs".into(), duration_ms.to_string());
    }
}

/// 预览刚接管播放条：看到一半的从上次的位置接着放，看完的和没看过的从头放。
pub(crate) fn resume_opened(model: &mut ShellViewModel) {
    let clip = playing_clip(&model.player);
    if !model.player.session.can_seek {
        return;
    }
    let Some(position) = resume_position(model, &clip.repo_id, &clip.asset_id) else {
        return;
    };
    if clip.duration_ms > 0 && position + TAIL_MS >= clip.duration_ms {
        return;
    }
    super::player::reduce(model, PlayerMessage::Seek(position));
}

/// 上次停下的位置。「继续」列表和素材详情里各有一份时用后打开的那一份。
///
/// 只有看到一半的才有；打开以后还没过半个百分点的也算，免得重开时丢了刚才那几秒。
pub(crate) fn resume_position(
    model: &ShellViewModel,
    repo_id: &str,
    asset_id: &str,
) -> Option<u64> {
    if asset_id.is_empty() || model.workspace.active_repo_id.as_deref() != Some(repo_id) {
        return None;
    }
    let opened = (model.inspect.current_asset_id() == Some(asset_id))
        .then_some(model.inspect.progress.as_ref())
        .flatten();
    let listed = model.continues.progress(asset_id);
    let latest = [opened, listed]
        .into_iter()
        .flatten()
        .max_by(|left, right| left.last_opened_at.cmp(&right.last_opened_at))?;
    (latest.status == IN_PROGRESS)
        .then_some(latest.position_ms)
        .flatten()
        .filter(|position| *position > 0)
}

#[cfg(test)]
mod tests;
