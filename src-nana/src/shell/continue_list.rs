//! 「继续」列表：没看完的影片、没听完的音频、没读完的书，按最后打开的先后排。
//!
//! 列表来自仓库的进度表（`list_continue_entries`），资源库摘要到了、进入「继续」页都重读一次；播放当中的进度
//! 写入成功后当场改这一行（`playback_progress.rs`），不用再读。看完的自动移走。
//!
//! 打开一条和打开搜索命中走同一条路：换到文件面板、读它所在的目录、开预览，再从上次的位置接着放。书走现有的
//! 打开方式，这里不跳到章节。右键「标为已完成」和「从头开始」都要后端写好了才改界面。

use crate::backend::services::repository::{
    AssetProgress, ContinueEntry, ProgressMarkRequest, ProgressRecordRequest,
};

use super::inspect::support::classify;
use super::inspect::{PreviewKind, SearchRow};
use super::media_formats::is_video;
use super::playback_progress::{self, FINISHED};
use super::player::PlayerMessage;
use super::status::FailureSource;
use super::{ShellMessage, ShellViewModel, WorkspacePanel};

/// 一条未完成的内容是哪一类，按扩展名分：认得的视频是影片，认得的音频是音频，其余都是书。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ContinueKind {
    Video,
    Audio,
    Book,
}

impl ContinueKind {
    pub(crate) fn of(extension: &str) -> Self {
        if is_video(extension) {
            Self::Video
        } else if matches!(classify(extension), PreviewKind::Media) {
            Self::Audio
        } else {
            Self::Book
        }
    }

    /// 行尾按钮上的字。
    pub(crate) fn action(self) -> &'static str {
        match self {
            Self::Video => "继续看",
            Self::Audio => "继续听",
            Self::Book => "继续读",
        }
    }
}

/// 页头的分段。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ContinueFilter {
    #[default]
    All,
    Video,
    Audio,
    Book,
}

impl ContinueFilter {
    pub(crate) const ALL: [Self; 4] = [Self::All, Self::Video, Self::Audio, Self::Book];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::All => "全部",
            Self::Video => "影片",
            Self::Audio => "音频",
            Self::Book => "书",
        }
    }

    pub(crate) fn accepts(self, kind: ContinueKind) -> bool {
        match self {
            Self::All => true,
            Self::Video => kind == ContinueKind::Video,
            Self::Audio => kind == ContinueKind::Audio,
            Self::Book => kind == ContinueKind::Book,
        }
    }
}

/// 右键菜单里的两个动作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContinueMark {
    /// 标为已完成：从列表里移走，下次打开从头放。
    Finished,
    /// 从头开始：清掉进度，接着打开它。
    Restart,
}

impl ContinueMark {
    /// 后端接口里的动作名。
    fn action(self) -> &'static str {
        match self {
            Self::Finished => "finished",
            Self::Restart => "restart",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Finished => "标为已完成",
            Self::Restart => "从头开始",
        }
    }
}

/// 打开着的右键菜单：对着哪一条、落点在哪。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ContinueMenu {
    pub asset_id: String,
    pub x: f32,
    pub y: f32,
}

/// 「继续」和播放进度的消息。
#[derive(Clone, Debug)]
pub enum ContinueMessage {
    /// 重读列表（出错后的「重试」）。
    Reload,
    Loaded {
        generation: u64,
        result: Result<Vec<ContinueEntry>, String>,
    },
    SetFilter(ContinueFilter),
    /// 点了一行或行尾按钮。
    Open(String),
    OpenMenu {
        asset_id: String,
        x: f32,
        y: f32,
    },
    CloseMenu,
    Mark {
        asset_id: String,
        mark: ContinueMark,
    },
    Marked {
        repo_id: String,
        asset_id: String,
        mark: ContinueMark,
        result: Result<(), String>,
    },
    /// 播放进度写入回来了。
    Recorded {
        repo_id: String,
        asset_id: String,
        result: Result<AssetProgress, String>,
    },
}

/// 交给仓库查询服务的请求。
#[derive(Clone, Debug)]
pub(crate) enum ProgressEffect {
    List {
        repo_id: String,
        generation: u64,
    },
    Record(ProgressRecordRequest),
    Mark {
        request: ProgressMarkRequest,
        asset_id: String,
        mark: ContinueMark,
    },
}

/// 「继续」列表的状态。
#[derive(Clone, Debug, Default)]
pub struct ContinueState {
    /// 未完成的条目，最后打开的在前。
    entries: Vec<ContinueEntry>,
    pub(crate) loading: bool,
    pub(crate) error: String,
    pub(crate) filter: ContinueFilter,
    pub(crate) menu: Option<ContinueMenu>,
    /// 读取的代次：换仓库、又发了一次读取以后，先前的结果丢掉。
    generation: u64,
    effects: Vec<ProgressEffect>,
    /// 验收场景固定的「现在」（Unix 秒），时间标签不随真实日期变。
    fixed_now: Option<i64>,
}

impl ContinueState {
    pub(crate) fn entries(&self) -> &[ContinueEntry] {
        &self.entries
    }

    /// 没看完的有几条，侧栏的计数读它。
    pub(crate) fn count(&self) -> usize {
        self.entries.len()
    }

    /// 时间标签按哪一刻算。
    pub(crate) fn now(&self) -> i64 {
        self.fixed_now.unwrap_or_else(|| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_secs() as i64)
                .unwrap_or_default()
        })
    }

    pub(super) fn entry(&self, asset_id: &str) -> Option<&ContinueEntry> {
        self.entries
            .iter()
            .find(|item| item.progress_asset() == Some(asset_id))
    }

    pub(super) fn progress(&self, asset_id: &str) -> Option<&AssetProgress> {
        self.entry(asset_id).map(|item| &item.progress)
    }

    pub(super) fn push_effect(&mut self, effect: ProgressEffect) {
        self.effects.push(effect);
    }

    pub(crate) fn take_effects(&mut self) -> Vec<ProgressEffect> {
        std::mem::take(&mut self.effects)
    }

    #[cfg(any(test, feature = "acceptance"))]
    pub(super) fn fix_now(&mut self, now: Option<i64>) {
        self.fixed_now = now;
    }

    /// 最近一次读取的代次，场景和测试按它交回结果。
    #[cfg(any(test, feature = "acceptance"))]
    pub(super) fn generation(&self) -> u64 {
        self.generation
    }

    /// 换了仓库：清掉上一个仓库的列表，在途的读取作废。分段留着。
    pub(super) fn clear(&mut self) {
        self.entries.clear();
        self.loading = false;
        self.error.clear();
        self.menu = None;
        self.generation = self.generation.wrapping_add(1);
    }

    /// 读一次列表。已经有内容时留着旧的，读回来再换。
    fn load(&mut self, repo_id: &str) {
        self.generation = self.generation.wrapping_add(1);
        self.loading = true;
        self.effects.push(ProgressEffect::List {
            repo_id: repo_id.to_string(),
            generation: self.generation,
        });
    }

    fn loaded(&mut self, generation: u64, result: Result<Vec<ContinueEntry>, String>) {
        if generation != self.generation {
            eprintln!("Nana 丢掉过期的「继续」列表：第 {generation} 次读取");
            return;
        }
        self.loading = false;
        match result {
            Ok(entries) => {
                self.error.clear();
                self.entries = entries;
                self.drop_stale_menu();
            }
            Err(error) => {
                eprintln!("Nana 读取「继续」列表失败：{error}");
                self.error = error;
            }
        }
    }

    /// 一个素材的进度变了。看完、清掉的移走；已经在列表里的换上新进度、挪到最前；新出现的交回 `true`，
    /// 由调用方重读列表补上它的标题和封面。
    fn apply(&mut self, asset_id: &str, progress: Option<&AssetProgress>) -> bool {
        let index = self
            .entries
            .iter()
            .position(|item| item.progress_asset() == Some(asset_id));
        let unfinished =
            progress.filter(|progress| progress.status != FINISHED && progress.percent > 0.0);
        match (index, unfinished) {
            (Some(index), Some(progress)) => {
                let mut item = self.entries.remove(index);
                item.progress = progress.clone();
                self.entries.insert(0, item);
                false
            }
            (Some(index), None) => {
                self.entries.remove(index);
                self.drop_stale_menu();
                false
            }
            (None, unfinished) => unfinished.is_some(),
        }
    }

    /// 菜单对着的那一条不在了，菜单跟着收起。
    fn drop_stale_menu(&mut self) {
        let gone = self
            .menu
            .as_ref()
            .is_some_and(|menu| self.entry(&menu.asset_id).is_none());
        if gone {
            self.menu = None;
        }
    }
}

/// 这一条是哪个素材。
trait ProgressAsset {
    fn progress_asset(&self) -> Option<&str>;
}

impl ProgressAsset for ContinueEntry {
    fn progress_asset(&self) -> Option<&str> {
        self.entry.asset_id.as_deref()
    }
}

impl ShellViewModel {
    /// 重读当前资源库的「继续」列表：摘要到了、进入「继续」页时调。没有资源库时不读。
    pub(super) fn reload_continue(&mut self) {
        if let Some(repo_id) = self.workspace.active_repo_id.clone() {
            self.continues.load(&repo_id);
        }
    }

    /// 播放进度落到「继续」列表上；新出现的条目要重读才有标题和封面。
    pub(super) fn note_continue_progress(
        &mut self,
        asset_id: &str,
        progress: Option<&AssetProgress>,
    ) {
        if self.continues.apply(asset_id, progress) {
            self.reload_continue();
        }
    }
}

/// 「继续」和播放进度的归约。
pub(super) fn reduce(model: &mut ShellViewModel, message: ContinueMessage) {
    match message {
        ContinueMessage::Reload => model.reload_continue(),
        ContinueMessage::Loaded { generation, result } => {
            model.continues.loaded(generation, result)
        }
        ContinueMessage::SetFilter(filter) => model.continues.filter = filter,
        ContinueMessage::Open(asset_id) => open(model, &asset_id),
        ContinueMessage::OpenMenu { asset_id, x, y } => {
            if model.continues.entry(&asset_id).is_some() {
                model.continues.menu = Some(ContinueMenu { asset_id, x, y });
            }
        }
        ContinueMessage::CloseMenu => model.continues.menu = None,
        ContinueMessage::Mark { asset_id, mark } => {
            model.continues.menu = None;
            request_mark(model, asset_id, mark);
        }
        ContinueMessage::Marked {
            repo_id,
            asset_id,
            mark,
            result,
        } => marked(model, &repo_id, &asset_id, mark, result),
        ContinueMessage::Recorded {
            repo_id,
            asset_id,
            result,
        } => playback_progress::recorded(model, &repo_id, &asset_id, result),
    }
}

/// 打开一条：预览页读好以后从上次的位置接着放（`playback_progress::resume_opened`）。
fn open(model: &mut ShellViewModel, asset_id: &str) {
    let Some(item) = model.continues.entry(asset_id).cloned() else {
        eprintln!("Nana 要打开的条目已经不在「继续」里：{asset_id}");
        return;
    };
    open_entry(model, &item);
}

fn open_entry(model: &mut ShellViewModel, item: &ContinueEntry) {
    let Some(repo_id) = model.workspace.active_repo_id.clone() else {
        eprintln!("Nana 没有活动资源库，不能打开「继续」里的条目");
        return;
    };
    let entry = &item.entry;
    // 播放条里装着的就是它：预览页接上现在的声音，停着的接着放。
    let mirrored = model
        .player
        .mirrors_preview(Some(&repo_id), Some(&entry.path));
    super::inspect::search::open_hit(
        model,
        SearchRow {
            repo_id,
            asset_id: entry.asset_id.clone().unwrap_or_default(),
            path: entry.path.clone(),
            filename: entry.name.clone(),
            repo_name: model.repository_name.clone(),
            tags: entry.tags.clone(),
            metadata: entry.metadata.clone(),
            asset_kind: entry.asset_kind.clone(),
            thumbnail_path: entry.thumbnail_path.clone(),
        },
    );
    if mirrored {
        super::player::reduce(model, PlayerMessage::SetPlaying(true));
    }
}

/// 发出「标为已完成」或「从头开始」。播放条里等着写的旧位置先作废，免得随后又写回去。
fn request_mark(model: &mut ShellViewModel, asset_id: String, mark: ContinueMark) {
    let Some(repo_id) = model.workspace.active_repo_id.clone() else {
        eprintln!("Nana 没有活动资源库，不能「{}」", mark.label());
        return;
    };
    let asset_ids = vec![asset_id.clone()];
    model.progress_gate.forget(&repo_id, &asset_ids);
    model.continues.push_effect(ProgressEffect::Mark {
        request: ProgressMarkRequest {
            repo_id,
            asset_ids,
            action: mark.action().into(),
        },
        asset_id,
        mark,
    });
}

/// 标记的结果。失败时列表不动，原因写进状态区。
fn marked(
    model: &mut ShellViewModel,
    repo_id: &str,
    asset_id: &str,
    mark: ContinueMark,
    result: Result<(), String>,
) {
    if model.workspace.active_repo_id.as_deref() != Some(repo_id) {
        eprintln!("Nana 忽略别的资源库的进度标记：{repo_id}");
        return;
    }
    if let Err(error) = result {
        model.status.fail(
            FailureSource::Player,
            format!("「{}」没有成功：{error}", mark.label()),
        );
        return;
    }
    let item = model.continues.entry(asset_id).cloned();
    match mark {
        ContinueMark::Finished => {
            let finished = item.map(|item| AssetProgress {
                status: FINISHED.into(),
                percent: 100.0,
                ..item.progress
            });
            playback_progress::land(model, repo_id, asset_id, finished.as_ref());
        }
        ContinueMark::Restart => {
            playback_progress::land(model, repo_id, asset_id, None);
            // 等结果时已经离开这一页的，只清进度，不把人拉走。
            let Some(item) = item.filter(|_| model.workspace.panel == WorkspacePanel::Continue)
            else {
                return;
            };
            if model
                .player
                .mirrors_preview(Some(repo_id), Some(&item.entry.path))
            {
                super::player::reduce(model, PlayerMessage::Seek(0));
            }
            open_entry(model, &item);
        }
    }
}

/// 「继续」的消息包成壳层消息。
pub(crate) fn continue_message(message: ContinueMessage) -> ShellMessage {
    ShellMessage::Continue(message)
}

#[cfg(test)]
mod tests;
