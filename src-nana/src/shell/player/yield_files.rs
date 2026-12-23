//! 文件要改名、移动或删除时，播放器先放开它。
//!
//! 流式播放一直开着文件，Windows 上开着的文件（和它所在的文件夹）不能改名、移动。所以变更交出去之前，
//! 当前项在受影响的范围里就停下、记住位置、关掉会话；变更成功以后队列里的路径跟着换，再按播放从原位置接着放。
//! 不受影响的播放不打断。

use std::time::Duration;

use super::super::files::{FilesEffect, OrganizeEffect, normalize_path};
use super::super::{ShellViewModel, playback_progress};
use super::PlayerState;

/// 等解码线程关掉文件的上限。平时几毫秒就关了；磁盘卡住时不拖着窗口，变更照样交出去，失败会报出来。
const CLOSE_LIMIT: Duration = Duration::from_millis(300);

/// 一次变更动到哪些文件。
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
        } => {
            let parent = path.rsplit_once('/').map_or("", |(parent, _)| parent);
            let moved = vec![(path.clone(), join(parent, new_name))];
            (repo_id, Touched::Paths(vec![path.clone()]), moved)
        }
        FilesEffect::Move {
            repo_id,
            sources,
            parent,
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

/// 归约收尾：排着的变更里有动到当前项的，先放开它。
pub(in crate::shell) fn settle(model: &mut ShellViewModel) {
    let mut release = false;
    for effect in model.files.queued_effects() {
        let Some((repo_id, touched, moved)) = touched(effect) else {
            continue;
        };
        if model.player.repo_id.as_deref() != Some(repo_id) {
            continue;
        }
        model.player.expected_moves = moved;
        let playing = model.player.current_item().map(|item| item.path.as_str());
        release |= playing.is_some_and(|path| match &touched {
            Touched::Paths(paths) => paths.iter().any(|target| within(path, target)),
            Touched::Anything => true,
        });
    }
    if !release || model.player.stream.is_none() {
        return;
    }
    let clip = playback_progress::playing_clip(&model.player);
    if clip.playing {
        playback_progress::on_pause(model, clip);
    }
    model.player.let_go();
    model.player.publish(&mut model.inspect);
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
        self.cursor_item = None;
        self.loaded_item = None;
        self.wants_playing = false;
        self.session.status = "paused".into();
        self.resume = self
            .current_id
            .clone()
            .map(|item_id| (item_id, self.session.current_time_ms));
    }

    /// 变更有结果了：成功就按交出去时算好的新路径换，失败就作废。
    pub(in crate::shell) fn settle_expected_moves(&mut self, succeeded: bool) {
        let moved = std::mem::take(&mut self.expected_moves);
        if succeeded {
            self.follow_moves(&moved);
        }
    }

    /// 队列里的路径跟着文件走，文件夹下面的也算。每个路径只换一次，两个文件互换名字时不会换回来。
    pub(in crate::shell) fn follow_moves(&mut self, moved: &[(String, String)]) {
        for item in &mut self.queue {
            let Some((from, to)) = moved.iter().find(|(from, _)| within(&item.path, from)) else {
                continue;
            };
            let rest = item.path[normalize_path(from).len()..].to_string();
            item.path = format!("{to}{rest}");
            if rest.is_empty() {
                let name = to.rsplit('/').next().unwrap_or(to);
                item.filename = name.to_string();
                if let Some((_, extension)) = name.rsplit_once('.') {
                    item.extension = extension.to_string();
                }
            }
            // 旧的绝对路径已经不对了，打开时按仓库重新找。
            item.local_absolute_path = None;
        }
    }
}
