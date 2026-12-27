//! 播放进度的回归：记什么、多久记一次、一次一笔，以及打开时从哪里接着放。

use std::collections::BTreeMap;

use crate::backend::services::repository::{
    AssetDetail, AssetProgress, AssetSummary, ProgressRecordRequest,
};
use crate::frame_clock::FrameStep;
use crate::shell::continue_list::{ContinueMessage, ProgressEffect};
use crate::shell::player::PlayerMessage;
use crate::shell::player_view::bar::BarProps;
use crate::shell::{InspectEffect, InspectMessage, ShellMessage, ShellPage, ShellViewModel};

use super::{Mark, Moment, PlayingClip, record_request, should_persist};

const PATH: &str = "voice/track.wav";
const ASSET: &str = "voice-track.wav";
const REPO: &str = "acceptance-repo";

fn clip(current_ms: u64, duration_ms: u64) -> PlayingClip {
    PlayingClip {
        playing: true,
        repo_id: REPO.into(),
        path: PATH.into(),
        asset_id: ASSET.into(),
        current_ms,
        duration_ms,
    }
}

/// 到 95% 和自然结束都是完成；其余按四舍五入的百分比记。
#[test]
fn requests_round_the_percent_and_finish_near_the_end() {
    let half = record_request(Moment::TimeUpdate, &clip(0, 120_000), 60_400);
    assert_eq!((half.percent, half.finished), (50.0, false));
    assert_eq!(half.position_ms, Some(60_400));
    let peek = record_request(Moment::TimeUpdate, &clip(0, 5_400_000), 1_000);
    assert_eq!(peek.percent, 0.0, "只点开看了一眼的不进「继续」");
    let almost = record_request(Moment::TimeUpdate, &clip(0, 120_000), 114_000);
    assert_eq!((almost.percent, almost.finished), (100.0, true));
    assert_eq!(almost.position_ms, Some(120_000));
    let ended = record_request(Moment::Ended, &clip(0, 0), 3_000);
    assert!(ended.finished, "不知道总长时自然结束也算完成");
    assert_eq!((ended.position_ms, ended.duration_ms), (Some(3_000), None));
}

#[test]
fn time_updates_are_throttled_but_pauses_and_endings_are_not() {
    let mark = Some(Mark {
        saved_at_ms: 1_000,
        saved_second: 3,
    });
    let update = |current, now| should_persist(Moment::TimeUpdate, current, 120_000, mark, now);
    assert!(!update(4_000, 2_000), "不到 5 秒也不到 15 秒");
    assert!(update(4_000, 16_000), "过了 15 秒要写");
    assert!(update(8_000, 2_000), "进度过了 5 秒要写");
    assert!(!should_persist(Moment::TimeUpdate, 0, 120_000, None, 0));
    assert!(!should_persist(Moment::Pause, 0, 120_000, None, 0));
    assert!(should_persist(Moment::Pause, 4_000, 120_000, mark, 1_100));
    assert!(should_persist(Moment::Ended, 0, 0, None, 0));
}

/// 普通音频也记，写进进度表而不是元数据；离开预览页接着放照样记。
#[test]
fn any_audio_records_progress_without_touching_metadata() {
    let mut model = preview(None);
    tick(&mut model, 1_000);
    let first = take_record(&mut model).expect("第一拍要写");
    assert_eq!(first.asset_id, ASSET);
    assert!(!first.finished);
    assert!(first.duration_ms.is_some_and(|ms| ms >= 29_000));
    assert!(
        !model
            .inspect
            .take_effects()
            .iter()
            .any(|effect| matches!(effect, InspectEffect::SaveMetadata { .. })),
        "播放不写元数据"
    );
    finish(&mut model, &first);

    tick(&mut model, 1_000);
    assert!(take_record(&mut model).is_none(), "不到 5 秒不重复写");
    tick(&mut model, 4_000);
    let later = take_record(&mut model).expect("进度过了 5 秒要再写");
    finish(&mut model, &later);

    model.reduce(ShellMessage::OpenDirectory(String::new()));
    model.reduce(ShellMessage::Player(PlayerMessage::SetPlaying(true)));
    tick(&mut model, 6_000);
    assert!(take_record(&mut model).is_some(), "离开预览页也记");
}

/// 上一笔还没回来时不并发：只留最新的一笔，回来以后再发。失败不打断播放。
#[test]
fn writes_for_one_file_go_out_one_at_a_time() {
    let mut model = preview(None);
    tick(&mut model, 1_000);
    let first = take_record(&mut model).expect("第一笔");
    tick(&mut model, 6_000);
    tick(&mut model, 6_000);
    assert!(take_record(&mut model).is_none(), "上一笔还在路上");
    model.reduce(ShellMessage::Continue(ContinueMessage::Recorded {
        repo_id: REPO.into(),
        asset_id: ASSET.into(),
        result: Err("磁盘满了".into()),
    }));
    let last = take_record(&mut model).expect("回来以后发最新的一笔");
    assert!(last.position_ms > Some(12_000) && last.position_ms > first.position_ms);
    assert_eq!(model.player.session.status, "playing", "写入失败不打断播放");
    assert!(model.status.failure().is_none(), "写入失败只记日志");
}

/// 看到一半的从上次的位置接着放，看完的和没看过的从头放。
#[test]
fn opening_resumes_unfinished_files_only() {
    let position = |progress| preview(progress).player.session.current_time_ms;
    assert_eq!(position(Some(progress("inProgress", 12_000))), 12_000);
    assert_eq!(position(Some(progress("finished", 30_000))), 0);
    assert_eq!(position(None), 0);
    assert_eq!(
        position(Some(progress("inProgress", 29_800))),
        0,
        "停在最后一秒里的从头放"
    );
}

/// 接着上次放时播放条说一声从哪里接的；自己跳到别处、从头放时不说。
#[test]
fn the_bar_says_where_it_resumed() {
    let line = |model: &ShellViewModel| BarProps::from_model(model).subtitle();
    let mut model = preview(Some(progress("inProgress", 12_000)));
    assert_eq!(line(&model), "上次停在 0:12，已接着播放");
    model.reduce(ShellMessage::Player(PlayerMessage::Seek(3_000)));
    assert!(!line(&model).contains("上次停在"));
    model.reduce(ShellMessage::Player(PlayerMessage::Seek(12_000)));
    assert!(!line(&model).contains("上次停在"), "跳回那里不算接着放");
    assert!(!line(&preview(None)).contains("上次停在"));
}

/// 写入成功后，正在看的素材和文件列表的行跟着变；进度表的值优先于旧的收听字段。
#[test]
fn recorded_progress_reaches_the_open_asset_and_its_row() {
    let mut model = preview(None);
    model.reduce(ShellMessage::Continue(ContinueMessage::Recorded {
        repo_id: REPO.into(),
        asset_id: ASSET.into(),
        result: Ok(progress("finished", 30_000)),
    }));
    assert_eq!(
        model.inspect.progress.as_ref().map(|item| item.percent),
        Some(40.0)
    );
    let metadata = &model.files.rows[0].metadata;
    assert_eq!(metadata["progressStatus"], "finished");
    assert_eq!(super::listening_status(metadata), "listened");
    let legacy = BTreeMap::from([("listeningStatus".to_string(), "unlistened".into())]);
    assert_eq!(super::listening_status(&legacy), "unlistened");
}

fn progress(status: &str, position_ms: u64) -> AssetProgress {
    AssetProgress {
        status: status.into(),
        percent: 40.0,
        position_ms: Some(position_ms),
        duration_ms: Some(30_000),
        position_label: None,
        last_opened_at: "2026-12-23T21:14:00Z".into(),
    }
}

fn tick(model: &mut ShellViewModel, ms: u64) {
    crate::shell::poll_timers(model, FrameStep::millis(ms));
}

fn take_record(model: &mut ShellViewModel) -> Option<ProgressRecordRequest> {
    model
        .continues
        .take_effects()
        .into_iter()
        .find_map(|effect| match effect {
            ProgressEffect::Record(request) => Some(request),
            _ => None,
        })
}

fn finish(model: &mut ShellViewModel, request: &ProgressRecordRequest) {
    model.reduce(ShellMessage::Continue(ContinueMessage::Recorded {
        repo_id: request.repo_id.clone(),
        asset_id: request.asset_id.clone(),
        result: Ok(AssetProgress {
            percent: request.percent,
            ..progress("inProgress", request.position_ms.unwrap_or_default())
        }),
    }));
}

/// 预览页读好一段 30 秒的普通音频，正在播放。`progress` 是素材详情带来的进度。
fn preview(progress: Option<AssetProgress>) -> ShellViewModel {
    let mut model = ShellViewModel::for_page(ShellPage::SelectedFile);
    model.files.rows = vec![file_row()].into();
    model.reduce(ShellMessage::SelectFile {
        path: PATH.into(),
        asset_id: Some(ASSET.into()),
    });
    model.reduce(ShellMessage::AssetDetailLoaded(Ok(detail(progress))));
    let (path, generation) = model
        .inspect
        .take_effects()
        .into_iter()
        .find_map(|effect| match effect {
            InspectEffect::LoadMedia {
                path, generation, ..
            } => Some((path, generation)),
            _ => None,
        })
        .expect("打开音频预览要去读字节");
    model.acceptance_scene = false;
    let bytes = pcm_wav(8_000, &vec![128u8; 8_000 * 30]);
    let parts = crate::shell::preview_media_parts(REPO, &bytes).expect("wav");
    model.reduce(ShellMessage::Inspect(InspectMessage::MediaLoaded {
        path,
        generation,
        result: Ok(parts.session),
        pcm: parts.pcm,
        frames: parts.frames,
        prep: crate::shell::SourcePrep::default(),
    }));
    model.reduce(ShellMessage::Player(PlayerMessage::SetPlaying(true)));
    model.continues.take_effects();
    model
}

fn file_row() -> crate::shell::FileRow {
    crate::shell::FileRow {
        work_folder: None,
        asset_kind: None,
        asset_group: None,
        size_bytes: 0,
        protected_tip: String::new(),
        content: Default::default(),
        path: PATH.into(),
        name: "track.wav".into(),
        kind: "file".into(),
        asset_id: Some(ASSET.into()),
        is_virtual: false,
        local_absolute_path: None,
        thumbnail_path: None,
        hardlink_state: None,
        extension: Some("wav".into()),
        pixel_width: 0,
        pixel_height: 0,
        texture_ready: false,
        palette: Vec::new(),
        size_label: String::new(),
        modified_at: String::new(),
        tags: Vec::new(),
        alias_paths: Vec::new(),
        thumbnail_custom: false,
        provider_id: None,
        provider_item_id: None,
        source_payload: None,
        metadata: BTreeMap::new(),
    }
}

fn detail(progress: Option<AssetProgress>) -> AssetDetail {
    AssetDetail {
        asset_kind: None,
        summary: AssetSummary {
            work_folder: None,
            within_work: false,
            added_to_library_at: None,
            asset_id: ASSET.into(),
            repo_id: "acceptance-repo".into(),
            path: PATH.into(),
            extension: "wav".into(),
            filename: "track.wav".into(),
            size_bytes: 1,
            size_label: "1 B".into(),
            status: "ready".into(),
            modified_at: String::new(),
            last_accessed_at: None,
            version: 1,
            tags: Vec::new(),
            thumbnail_path: None,
            hardlink_group_id: None,
            hardlink_state: None,
            is_virtual: false,
            provider_id: None,
            provider_item_id: None,
            source_payload: None,
            local_absolute_path: None,
        },
        metadata: Vec::new(),
        revisions: Vec::new(),
        can_undo: false,
        can_redo: false,
        progress,
    }
}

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
