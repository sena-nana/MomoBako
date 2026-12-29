//! 预览页的「同组」列表：正在看的素材所在的专辑、作品或系列，按组内次序列出整个资源库里的成员。
//!
//! 哪些素材成组由资源库类型插件声明，成员由后端按整个资源库给出，这里不认具体是哪种类型。
//! 点一行打开那个成员，不要求它在当前文件列表里；音频组能随机播放，能放的组能整组加进播放集。
//! 归约结束时 [`settle`] 对照正在预览的素材决定要不要读；换到同组的另一个成员时列表留着，在后台重读。
//! - `shell/group_list/projection.rs`：每一行写什么、听过几轨、缺哪几集；
//! - `shell/group_list/view.rs`：列表的画法。

use super::asset_key::AssetKey;
use super::files::FilesMessage;
use super::player::{GroupTrack, PlayerEffect};
use super::{ShellMessage, ShellPage, ShellViewModel, files_view, inspect_view};
use crate::backend::services::repository::{
    AssetGroup, AssetGroupMember, AssetGroupMembers, AssetProgress, ExpectedEntry,
    PlaylistItemsByPathsAddRequest,
};

mod projection;
mod view;

use projection::listed;
pub(super) use projection::{
    Beside, GroupHead, GroupRow, RowMark, beside, episode_line, episode_list, media_height,
    missing_label, tally, track_list, unit, volume_heading,
};
pub(super) use view::{
    GroupSignals, cell, filling, group_card, playlist_menu, row_mark, row_progress,
};

/// 问的是哪个素材：仓库编号和素材编号。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupTarget {
    pub repo_id: String,
    pub asset_id: String,
}

#[derive(Clone, Debug)]
pub enum GroupMessage {
    /// 成员读回来了。`seq` 不是最近发出的那一次时丢掉。
    Loaded {
        seq: u64,
        target: GroupTarget,
        result: Result<Option<AssetGroupMembers>, String>,
    },
    /// 打开一个成员的预览。
    Open(String),
    /// 随机播放整组。
    Shuffle,
    /// 整组按次序加进这个播放集。
    AddTo(String),
}

pub(crate) fn group_message(message: GroupMessage) -> ShellMessage {
    ShellMessage::Group(message)
}

/// 同组列表的状态。
#[derive(Clone, Debug, Default)]
pub struct GroupListState {
    /// 成员是替哪个素材读的，或者正在替它读。
    asked: Option<GroupTarget>,
    /// 元数据或文件变过，读到的成员可能不准了。
    stale: bool,
    repo_id: String,
    pub(super) members: Option<AssetGroupMembers>,
    requests: Vec<(u64, GroupTarget)>,
    /// 最近一次读取的序号；离开预览也不归零，晚到的旧结果认不成新的。
    seq: u64,
    /// 给哪一次读到的成员排过缩略图。
    offered: Option<u64>,
    /// 最近一次读取还没回来。
    loading: bool,
    /// 最近一次没读成。留着的列表可能是旧的，不能照它写。
    failed: bool,
}

impl GroupListState {
    pub(crate) fn take_requests(&mut self) -> Vec<(u64, GroupTarget)> {
        std::mem::take(&mut self.requests)
    }

    /// 最近读到的是第几次；还在读时没有变。
    pub(super) fn revision(&self) -> u64 {
        if self.loading { 0 } else { self.seq }
    }

    /// 分组用的字段、文件或类型插件变过：下一次归约收尾时重读。
    pub(super) fn mark_stale(&mut self) {
        self.stale = true;
    }

    /// 一个素材的进度变了，列表里那一行跟着变。`None` 是进度已经清掉。
    pub(super) fn note_progress(&mut self, asset_id: &str, progress: Option<&AssetProgress>) {
        if let Some(member) = self
            .members
            .iter_mut()
            .flat_map(|members| &mut members.members)
            .find(|member| member.asset_id == asset_id)
        {
            // 正在路上的结果读的是写入以前的进度，回来以后再读一次。
            self.stale |= self.loading;
            member.progress = progress.cloned();
            if member.duration_ms.is_none() {
                member.duration_ms = progress.and_then(|progress| progress.duration_ms);
            }
        }
    }

    /// 这一份成员第一次在视频页上用到，要给没有缩略图的排生成。
    pub(super) fn take_fresh(&mut self) -> bool {
        let fresh = !self.loading && self.members.is_some() && self.offered != Some(self.seq);
        if fresh {
            self.offered = Some(self.seq);
        }
        fresh
    }

    /// 后来生成、另选或清掉的缩略图写回成员。
    pub(super) fn note_thumbnail(&mut self, repo_id: &str, path: &str, thumbnail: Option<&str>) {
        if self.repo_id != repo_id {
            return;
        }
        let members = self.members.iter_mut().flat_map(|one| &mut one.members);
        for member in members.filter(|member| member.path == path) {
            member.thumbnail_path = thumbnail.map(str::to_string);
        }
    }

    #[cfg(test)]
    pub(super) fn members(&self) -> Option<&AssetGroupMembers> {
        self.members.as_ref()
    }

    fn clear(&mut self) {
        self.members = None;
        self.repo_id.clear();
    }

    fn holds(&self, repo_id: &str, matches: impl Fn(&AssetGroupMember) -> bool) -> bool {
        self.repo_id == repo_id
            && self
                .members
                .as_ref()
                .is_some_and(|members| members.members.iter().any(matches))
    }
}

/// 正在看的素材和谁同组。
pub(super) enum GroupRead<'a> {
    /// 还没读回来。
    Waiting,
    /// 没读成，不知道同组有哪些文件。
    Failed,
    /// 不成组。
    Alone,
    /// `others` 是同组其他本地文件的素材编号，放不了的也算；在线条目改不了，不算。
    Members {
        group: &'a AssetGroup,
        others: Vec<String>,
        /// 还有字幕、歌词这些放不了的，不能用组的量词数。
        companions: bool,
        /// 同组还有几个在线条目。
        online: usize,
    },
}

/// 正在看的素材的同组文件。预览时总会读，别处只在候选会动到分组字段时读（见 [`settle`]）。
pub(super) fn members_of_current(model: &ShellViewModel) -> GroupRead<'_> {
    let state = &model.group_list;
    let current = model.inspect.current_asset_id();
    let asked = state.asked.as_ref();
    let asked = asked.map(|target| AssetKey::new(&target.repo_id, &target.asset_id));
    if asked.is_none() || asked != model.inspect.current_asset() || state.stale || state.loading {
        return GroupRead::Waiting;
    }
    if state.failed {
        return GroupRead::Failed;
    }
    let Some(members) = &state.members else {
        return GroupRead::Alone;
    };
    GroupRead::Members {
        group: &members.group,
        companions: listed(members).len() < members.members.len(),
        online: members
            .members
            .iter()
            .filter(|member| member.is_virtual)
            .count(),
        others: members
            .members
            .iter()
            .filter(|member| !member.is_virtual && Some(member.asset_id.as_str()) != current)
            .map(|member| member.asset_id.clone())
            .collect(),
    }
}

/// 正在预览的成员；没有同组列表时没有。
pub(super) fn current_member(model: &ShellViewModel) -> Option<&str> {
    if !files_view::previewing(model) {
        return None;
    }
    let path = model.inspect.open_path()?;
    let members = model.group_list.members.as_ref()?;
    listed(members)
        .iter()
        .any(|member| member.path == path)
        .then_some(path)
}

/// 同组列表对得上正在看的文件时，这一组的键。
pub(super) fn shown_group(model: &ShellViewModel) -> Option<&str> {
    let members = model.group_list.members.as_ref()?;
    Some(members.group.key.as_str())
}

/// 这一组的标题和副标题；标题空着时当没有组。
pub(super) fn shown_heading(model: &ShellViewModel) -> Option<(String, String)> {
    let group = &model.group_list.members.as_ref()?.group;
    let title = group.title.trim();
    (!title.is_empty()).then(|| {
        let owner = group.subtitle.as_deref().unwrap_or_default().trim();
        (title.to_string(), owner.to_string())
    })
}

/// 和这个文件同组的成员，按组内次序，带上组的量词和标题。它不在组里时都是空的。
pub(super) fn members_around(
    model: &ShellViewModel,
    path: &str,
) -> (Option<String>, String, Vec<AssetGroupMember>) {
    let Some(members) = &model.group_list.members else {
        return Default::default();
    };
    let listed = listed(members);
    if !listed.iter().any(|member| member.path == path) {
        return Default::default();
    }
    let group = &members.group;
    (
        group.unit.clone(),
        group.title.trim().to_string(),
        listed.into_iter().cloned().collect(),
    )
}

/// 列出来的成员里这个路径是哪个素材。
pub(super) fn member_at(model: &ShellViewModel, repo_id: &str, path: &str) -> Option<String> {
    let state = &model.group_list;
    let members = state
        .members
        .as_ref()
        .filter(|_| state.repo_id == repo_id)?;
    listed(members)
        .into_iter()
        .find(|member| member.path == path)
        .map(|member| member.asset_id.clone())
}

/// 正在预览的那一行离列表顶多远，和一行多高。
pub(super) fn current_offset(model: &ShellViewModel) -> Option<(f32, f32)> {
    let rows = projection::GroupView::project(model).rows;
    let index = rows.iter().position(|row| row.current)?;
    Some((index as f32 * view::ROW_HEIGHT, view::ROW_HEIGHT))
}

/// 归约收尾：正在预览的素材换了就读它的成员，离开预览就清掉。
/// 右侧详情里的候选会动到分组字段时也读，写进整组要知道有哪些文件。
///
/// 素材详情读回以前还不知道素材编号，这时按路径认：新文件还在这一组里就留着列表，不闪一下。
pub(super) fn settle(model: &mut ShellViewModel) {
    if !files_view::previewing(model) && !super::completion::needs_group(model) {
        if model.group_list.asked.is_some() || model.group_list.members.is_some() {
            model.group_list = GroupListState {
                seq: model.group_list.seq,
                ..GroupListState::default()
            };
        }
        return;
    }
    let target = model
        .inspect
        .current_repo_id()
        .zip(model.inspect.current_asset_id())
        .map(|(repo_id, asset_id)| GroupTarget {
            repo_id: repo_id.to_string(),
            asset_id: asset_id.to_string(),
        });
    let state = &mut model.group_list;
    let Some(target) = target else {
        let repo_id = model.workspace.active_repo_id.as_deref().unwrap_or("");
        let path = model.inspect.open_path().unwrap_or("");
        if !state.holds(repo_id, |member| member.path == path) {
            state.clear();
        }
        state.asked = None;
        return;
    };
    if state.asked.as_ref() == Some(&target) && !state.stale {
        return;
    }
    if !state.holds(&target.repo_id, |member| member.asset_id == target.asset_id) {
        state.clear();
    }
    state.stale = false;
    state.asked = Some(target.clone());
    state.seq += 1;
    state.loading = true;
    state.requests = vec![(state.seq, target)];
}

pub(super) fn reduce(model: &mut ShellViewModel, message: GroupMessage) {
    match message {
        GroupMessage::Loaded {
            seq,
            target,
            result,
        } => loaded(model, seq, target, result),
        GroupMessage::Open(asset_id) => open(model, &asset_id),
        GroupMessage::Shuffle => shuffle(model),
        GroupMessage::AddTo(playlist_id) => add_to(model, playlist_id),
    }
}

fn loaded(
    model: &mut ShellViewModel,
    seq: u64,
    target: GroupTarget,
    result: Result<Option<AssetGroupMembers>, String>,
) {
    let state = &mut model.group_list;
    if state.seq != seq || state.asked.as_ref() != Some(&target) {
        return;
    }
    state.loading = false;
    state.failed = result.is_err();
    match result {
        Ok(members) => {
            state.repo_id = target.repo_id;
            state.members = members;
        }
        // 读过的列表留着，下次换素材或内容变化时再读。
        Err(error) => eprintln!("Nana 读取同组素材失败：{}：{error}", target.asset_id),
    }
}

/// 缩略图的结果也写回同组的成员和模型的贴图，那一格跟着换。
pub(super) fn note_thumbnails(model: &mut ShellViewModel, message: &FilesMessage) {
    let (repo_id, path, thumbnail) = match message {
        FilesMessage::ThumbnailEnsured {
            repo_id,
            path,
            result: Ok(ensured),
        } if ensured.thumbnail_path.is_some() => (repo_id, path, &ensured.thumbnail_path),
        FilesMessage::ThumbnailSaved {
            repo_id,
            path,
            thumbnail_path,
            ..
        } => (repo_id, path, thumbnail_path),
        _ => return,
    };
    let state = &mut model.group_list;
    state.note_thumbnail(repo_id, path, thumbnail.as_deref());
    super::beside::note_cover(model, repo_id, path, thumbnail.as_deref());
    super::duplicates::note_cover(model, repo_id, path, thumbnail.as_deref());
}

/// 列出来的本地成员里还没有缩略图的：路径和扩展名。
pub(super) fn bare_members(model: &ShellViewModel) -> Vec<(String, String, String)> {
    let members = model.group_list.members.iter().flat_map(listed);
    members
        .filter(|member| !member.is_virtual && member.thumbnail_path.is_none())
        .map(|member| {
            let asset_id = member.asset_id.clone();
            (member.path.clone(), member.extension.clone(), asset_id)
        })
        .collect()
}

/// 打开一个成员：在当前文件列表里就像双击那一行，不在时只换预览，不动列表所在的目录。
pub(super) fn open(model: &mut ShellViewModel, asset_id: &str) {
    let state = &model.group_list;
    let Some(member) = state
        .members
        .iter()
        .flat_map(|members| &members.members)
        .find(|member| member.asset_id == asset_id)
    else {
        eprintln!("Nana 同组列表里没有这个素材：{asset_id}");
        return;
    };
    let (repo_id, path) = (state.repo_id.clone(), member.path.clone());
    let context = super::files::FileContext::from_model(model);
    let listed = model
        .files
        .listed_rows(&context)
        .iter()
        .any(|row| row.path == path);
    if listed {
        let next = super::files::reduce(model, FilesMessage::OpenRow(path));
        debug_assert!(next.is_none(), "打开文件没有后续消息");
        return;
    }
    model.player.disarm_preview_audio();
    model.detail_asks.void();
    model.inspect.open_playlist_item(&path, &repo_id, asset_id);
    model.files.reveal_explicit_preview(&path);
    model.page = ShellPage::SelectedFile;
    inspect_view::seed_preview_facts(model, &path);
}

/// 整组换进播放队列，从随机一首开始放。
fn shuffle(model: &mut ShellViewModel) {
    let state = &model.group_list;
    let Some(members) = &state.members else {
        eprintln!("Nana 没有可以随机播放的同组素材");
        return;
    };
    let repo_id = state.repo_id.clone();
    let tracks = listed(members)
        .into_iter()
        .map(|member| GroupTrack {
            path: member.path.clone(),
            extension: member.extension.clone(),
            asset_id: member.asset_id.clone(),
            is_virtual: member.is_virtual,
        })
        .collect::<Vec<_>>();
    let seed = super::playback_progress::unix_now_ms();
    if let Err(error) = model
        .player
        .shuffle_tracks(&repo_id, &tracks, seed, &mut model.inspect)
    {
        model.player.note_failure(error);
    }
}

fn add_to(model: &mut ShellViewModel, playlist_id: String) {
    let writable = super::files::FileContext::from_model(model).writable;
    let state = &model.group_list;
    let Some(members) = state.members.as_ref().filter(|_| writable) else {
        eprintln!("Nana 现在不能把同组素材加进播放集：{playlist_id}");
        return;
    };
    let listed = listed(members);
    let paths = listed.iter().map(|member| member.path.clone()).collect();
    let expected = listed.iter().map(|member| ExpectedEntry {
        path: member.path.clone(),
        asset_id: member.asset_id.clone(),
    });
    let expected = expected.collect();
    model
        .player
        .push_effect(PlayerEffect::AddByPaths(PlaylistItemsByPathsAddRequest {
            repo_id: state.repo_id.clone(),
            playlist_id,
            paths,
            expected,
        }));
}

#[cfg(test)]
mod tests;
