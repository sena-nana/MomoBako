//! 直接播放一串文件（一张专辑、一位艺术家）：队列换成它们，从第一首开始。
//!
//! 这些条目不属于任何播放集，会话不存盘；放完一遍停下，换播放集或再播一组就整份换掉。

use super::super::files::FileRow;
use super::super::inspect::InspectState;
use super::preview::PreviewEntry;
use super::support::shuffle_order;
use super::{PlaybackMode, PlayerState, QueueItem};

/// 同组素材里要放的一项。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GroupTrack {
    pub path: String,
    pub extension: String,
    pub asset_id: String,
    pub is_virtual: bool,
}

impl PlayerState {
    /// 放 `rows` 里能播放的文件。一个都放不了时返回原因，队列不动。
    pub(super) fn play_files(
        &mut self,
        repo_id: &str,
        rows: &[FileRow],
        inspect: &mut InspectState,
    ) -> Result<(), String> {
        let items = rows
            .iter()
            .filter_map(|row| {
                let mut item = self.queued(&PreviewEntry {
                    repo_id,
                    path: &row.path,
                    extension: row.extension.as_deref().unwrap_or(""),
                    asset_id: row.asset_id.as_deref().unwrap_or(""),
                    is_virtual: row.is_virtual,
                })?;
                item.thumbnail_path = row.thumbnail_path.clone();
                item.local_absolute_path = row.local_absolute_path.clone();
                Some(item)
            })
            .collect::<Vec<_>>();
        self.replace_queue(repo_id, items, inspect)
    }

    /// 随机放一组：播放方式换成随机，按 `seed` 抽一项开始。一个都放不了时返回原因，队列和播放方式不动。
    pub(in crate::shell) fn shuffle_tracks(
        &mut self,
        repo_id: &str,
        tracks: &[GroupTrack],
        seed: u64,
        inspect: &mut InspectState,
    ) -> Result<(), String> {
        let mut items = tracks
            .iter()
            .filter_map(|track| {
                self.queued(&PreviewEntry {
                    repo_id,
                    path: &track.path,
                    extension: &track.extension,
                    asset_id: &track.asset_id,
                    is_virtual: track.is_virtual,
                })
            })
            .collect::<Vec<_>>();
        let ids = items.iter().map(|item| item.id.clone()).collect::<Vec<_>>();
        if let Some(first) = shuffle_order(None, &ids, seed).first() {
            // 队列从抽中的那一项开始，其余按原来的先后，随机次序在换队列时另排。
            let start = ids.iter().position(|id| id == first).unwrap_or_default();
            let first = items.remove(start);
            items.insert(0, first);
            self.shuffle_seed = seed.wrapping_add(1).max(1);
            self.mode = PlaybackMode::Shuffle;
        }
        self.replace_queue(repo_id, items, inspect)
    }

    /// 直接播放的一项。编号按路径取，不属于任何播放集。
    fn queued(&mut self, entry: &PreviewEntry<'_>) -> Option<QueueItem> {
        let mut item = self.preview_item(entry)?;
        item.id = format!("library:{}", entry.path);
        item.playlist_id = String::new();
        item.transient = false;
        Some(item)
    }

    /// 队列整份换成 `items`，从第一项开始放。
    fn replace_queue(
        &mut self,
        repo_id: &str,
        items: Vec<QueueItem>,
        inspect: &mut InspectState,
    ) -> Result<(), String> {
        let Some(first) = items.first().map(|item| item.id.clone()) else {
            eprintln!("Nana 这一组里没有能播放的文件：{repo_id}");
            return Err("这一组里没有能播放的文件".into());
        };
        self.stop_runtime(false, inspect);
        self.active_player_type_id = items.first().map(|item| item.player_type_id.clone());
        self.repo_id = Some(repo_id.to_string());
        self.queue = items;
        self.history.clear();
        // 随机次序从第一项排起，后面每一项都轮得到。
        self.current_id = Some(first.clone());
        self.shuffle_order.clear();
        if self.mode == PlaybackMode::Shuffle {
            self.ensure_shuffle();
        }
        self.play_item(&first, true);
        self.publish(inspect);
        Ok(())
    }
}
