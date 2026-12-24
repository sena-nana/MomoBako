//! 直接播放一串文件（一张专辑、一位艺术家）：队列换成它们，从第一首开始。
//!
//! 这些条目不属于任何播放集，会话不存盘；放完一遍停下，换播放集或再播一组就整份换掉。

use super::super::files::FileRow;
use super::super::inspect::InspectState;
use super::PlayerState;
use super::preview::PreviewEntry;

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
                let mut item = self.preview_item(&PreviewEntry {
                    repo_id,
                    path: &row.path,
                    extension: row.extension.as_deref().unwrap_or(""),
                    asset_id: row.asset_id.as_deref().unwrap_or(""),
                    is_virtual: row.is_virtual,
                })?;
                item.id = format!("library:{}", row.path);
                item.playlist_id = String::new();
                item.transient = false;
                item.thumbnail_path = row.thumbnail_path.clone();
                item.local_absolute_path = row.local_absolute_path.clone();
                Some(item)
            })
            .collect::<Vec<_>>();
        let Some(first) = items.first().map(|item| item.id.clone()) else {
            eprintln!("Nana 这一组里没有能播放的文件：{} 个", rows.len());
            return Err("这一组里没有能播放的文件".into());
        };
        self.stop_runtime(false, inspect);
        self.active_player_type_id = items.first().map(|item| item.player_type_id.clone());
        self.repo_id = Some(repo_id.to_string());
        self.queue = items;
        self.history.clear();
        self.current_id = None;
        self.shuffle_order.clear();
        if self.mode == super::PlaybackMode::Shuffle {
            self.ensure_shuffle();
        }
        self.play_item(&first, true);
        self.publish(inspect);
        Ok(())
    }
}
