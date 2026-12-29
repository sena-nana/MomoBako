//! 文件要改名、移动或删除时，播放器先放开它。
//!
//! 流式播放一直开着文件，Windows 上开着的文件（和它所在的文件夹）不能改名、移动。所以变更交出去之前，
//! 当前项在受影响的范围里就停下、记住位置、关掉会话；变更成功以后队列里的路径跟着换，再按播放从原位置接着放。
//! 变更途中按播放或切到受影响的条目时先等着，有了结果再装，免得又占住文件。
//! 不受影响的播放不打断。看图页和卡片上的动图走同一套：还占着文件的先放开，见 `shell/motion.rs` 的 `let_go`。

use std::time::Duration;

use super::super::files::{FilesEffect, OrganizeEffect, normalize_path};
use super::super::{ShellViewModel, motion, playback_progress};
use super::{PlayerEffect, PlayerState};

/// 等解码线程关掉文件的上限。平时几毫秒就关了；磁盘卡住时不拖着窗口，变更照样交出去，失败会报出来。
pub(in crate::shell) const CLOSE_LIMIT: Duration = Duration::from_millis(300);

/// 一次变更动到哪些文件。
#[derive(Clone, Debug)]
enum Touched {
    /// 这些路径，和它们下面的全部内容。
    Paths(Vec<String>),
    /// 事先不知道，按整个资源库算。
    Anything,
}

/// 变更动到的仓库和范围，以及事先就知道的新路径。不动现有文件的是 `None`。
fn touched(effect: &FilesEffect) -> Option<(&str, Touched, Vec<(String, String)>)> {
    let join = |parent: &str, name: &str| normalize_path(&format!("{parent}/{name}"));
    Some(match effect {
        FilesEffect::Rename {
            repo_id,
            path,
            new_name,
            ..
        } => {
            let parent = path.rsplit_once('/').map_or("", |(parent, _)| parent);
            let moved = vec![(path.clone(), join(parent, new_name))];
            (repo_id, Touched::Paths(vec![path.clone()]), moved)
        }
        FilesEffect::Move {
            repo_id,
            sources,
            parent,
            ..
        } => {
            let moved = sources
                .iter()
                .map(|path| {
                    let name = path.rsplit('/').next().unwrap_or(path);
                    (path.clone(), join(parent, name))
                })
                .collect();
            (repo_id, Touched::Paths(sources.clone()), moved)
        }
        // 这两种的结果里带着每个文件的新路径，不用猜。
        FilesEffect::RenameBatch { repo_id, items, .. } => {
            let paths = items.iter().map(|(path, _)| path.clone()).collect();
            (repo_id, Touched::Paths(paths), Vec::new())
        }
        FilesEffect::Organize(OrganizeEffect::Run(request)) => {
            let paths = request.items.iter().map(|item| item.path.clone());
            (
                &request.repo_id,
                Touched::Paths(paths.collect()),
                Vec::new(),
            )
        }
        FilesEffect::Organize(OrganizeEffect::Plan(request)) => {
            (&request.repo_id, Touched::Anything, Vec::new())
        }
        FilesEffect::ApplyOperation {
            request,
            moves_files: true,
        } => (&request.repo_id, Touched::Anything, Vec::new()),
        FilesEffect::MergeDuplicates { request, paths } => {
            (&request.repo_id, Touched::Paths(paths.clone()), Vec::new())
        }
        FilesEffect::Delete { repo_id, paths, .. } => {
            (repo_id, Touched::Paths(paths.clone()), Vec::new())
        }
        _ => return None,
    })
}

/// `path` 就是 `target`，或者在它下面。
fn within(path: &str, target: &str) -> bool {
    let target = normalize_path(target);
    path == target
        || path
            .strip_prefix(target.as_str())
            .is_some_and(|rest| rest.starts_with('/'))
}

/// 这次变更把 `path` 换到了哪；没动到时没有。
fn moved_to(path: &str, moved: &[(String, String)]) -> Option<String> {
    let (from, to) = moved.iter().find(|(from, _)| within(path, from))?;
    Some(format!("{to}{}", &path[normalize_path(from).len()..]))
}

/// 一次还没有结果的变更。同一个资源库同时只有一次。
#[derive(Clone, Debug)]
pub(super) struct Change {
    repo_id: String,
    touched: Touched,
    /// 事先就知道的新路径，成功以后照它换。
    moved: Vec<(String, String)>,
}

impl Change {
    fn covers(&self, repo_id: Option<&str>, path: &str) -> bool {
        repo_id == Some(self.repo_id.as_str())
            && match &self.touched {
                Touched::Paths(paths) => paths.iter().any(|target| within(path, target)),
                Touched::Anything => true,
            }
    }
}

/// `path` 正在改名、移动或删除，还没有结果。
pub(in crate::shell) fn changing(model: &ShellViewModel, repo_id: &str, path: &str) -> bool {
    let mut changes = model.player.changes.iter();
    changes.any(|change| change.covers(Some(repo_id), path))
}

/// 归约收尾：先定好资源库的变更锁，再记下排着的变更；当前项被动到时，开着的放开，正要装载的等变更有结果再装。
pub(in crate::shell) fn settle(model: &mut ShellViewModel) {
    let repo_id = model.workspace.active_repo_id.as_deref();
    model.files.settle_repository_lock(repo_id);
    for effect in model.files.queued_effects() {
        if let Some((repo_id, touched, moved)) = touched(effect) {
            let change = Change {
                repo_id: repo_id.to_string(),
                touched,
                moved,
            };
            let changes = &mut model.player.changes;
            changes.retain(|item| item.repo_id != change.repo_id);
            changes.push(change);
        }
    }
    motion::let_go(model);
    let player = &model.player;
    let blocked = player.current_item().is_some_and(|item| {
        let mut changes = player.changes.iter();
        changes.any(|change| change.covers(player.repo_id.as_deref(), &item.path))
    });
    if !blocked {
        return;
    }
    if model.player.stream.is_some() {
        let clip = playback_progress::playing_clip(&model.player);
        if clip.playing {
            playback_progress::on_pause(model, clip);
        }
        model.player.let_go();
        model.player.publish(&mut model.inspect);
    } else if model.player.session.status == "loading" {
        model.player.hold_load();
    }
}

/// 一次变更有结果了：队列里和正在预览的路径跟着换，推迟的装载补上。
///
/// `moved` 是结果里带回来的新路径；没有带时，成功就用交出去以前算好的。
pub(in crate::shell) fn settled(
    model: &mut ShellViewModel,
    repo_id: &str,
    succeeded: bool,
    moved: Option<&[(String, String)]>,
) {
    let player = &mut model.player;
    let index = player
        .changes
        .iter()
        .position(|item| item.repo_id == repo_id);
    let change = index.map(|index| player.changes.remove(index));
    let moved = match (moved, &change) {
        (Some(moved), _) => moved,
        (None, Some(change)) if succeeded => &change.moved,
        _ => &[],
    };
    if player.repo_id.as_deref() == Some(repo_id) {
        player.follow_moves(moved);
    }
    model
        .motion
        .follow_moves(repo_id, |path| moved_to(path, moved));
    if model.inspect.current_repo_id() == Some(repo_id) {
        let open = model.inspect.open_path();
        if let Some(path) = open.and_then(|path| moved_to(path, moved)) {
            model.inspect.follow_move(path);
        }
    }
    if change.is_none() {
        return;
    }
    let player = &mut model.player;
    let held = player.held_load.take();
    if held == Some(player.load_generation) {
        let wants_playing = player.wants_playing;
        player.reload_current(wants_playing);
        player.publish(&mut model.inspect);
    }
}

impl PlayerState {
    /// 停在现在的位置，关掉会话并等文件真正关上。再按播放会重新装载，从这里接着放。
    fn let_go(&mut self) {
        let Some(stream) = self.stream.take() else {
            return;
        };
        if !stream.close(CLOSE_LIMIT) {
            eprintln!("Nana 播放中的文件还没关上，变更可能会失败");
        }
        self.sync_tracks();
        self.cursor_item = None;
        self.loaded_item = None;
        self.wants_playing = false;
        self.session.status = "paused".into();
        self.resume = self
            .current_id
            .clone()
            .map(|item_id| (item_id, self.session.current_time_ms));
    }

    /// 当前项的装载等文件变更结束再做：没交出去的请求撤掉，交出去了的换代次，结果作废。
    fn hold_load(&mut self) {
        if self.held_load == Some(self.load_generation) {
            return;
        }
        let generation = self.load_generation;
        self.effects.retain(
            |effect| !matches!(effect, PlayerEffect::LoadItem { generation: item, .. } if *item == generation),
        );
        self.load_generation = generation.wrapping_add(1);
        self.held_load = Some(self.load_generation);
    }

    /// 队列里的路径跟着文件走，文件夹下面的也算。每个路径只换一次，两个文件互换名字时不会换回来。
    fn follow_moves(&mut self, moved: &[(String, String)]) {
        for item in &mut self.queue {
            let Some(path) = moved_to(&item.path, moved) else {
                continue;
            };
            let name = path.rsplit('/').next().unwrap_or(&path);
            if let Some((_, extension)) = name.rsplit_once('.') {
                item.extension = extension.to_string();
            }
            item.filename = name.to_string();
            item.path = path;
            // 旧的绝对路径已经不对了，打开时按仓库重新找。
            item.local_absolute_path = None;
        }
    }
}
