//! 搜索结果行的封面。结果行不是文件列表里的行，封面文件单独记在这里，和列表行走同一条解码、上传和回收的路
//! （`shell/files/thumbnail.rs`、`thumbnail_host.rs`）。

use std::collections::{HashMap, HashSet};

use super::FilesState;

impl FilesState {
    /// 换上结果行要用的封面。已经有纹理的（上一批结果或文件列表里画过的）接着用。
    pub(in crate::shell) fn set_search_covers(&mut self, paths: Vec<String>) {
        if self.search_covers.len() == paths.len()
            && paths
                .iter()
                .all(|path| self.search_covers.contains_key(path))
        {
            return;
        }
        // 重复的一列出来就有上万张，先收好文件列表里画过的，不逐张翻列表。
        let drawn = self.each_listed_row().filter(|row| row.texture_ready);
        let drawn = drawn.filter_map(|row| row.thumbnail_path.as_deref());
        let drawn = drawn.collect::<HashSet<_>>();
        let covers = paths
            .into_iter()
            .map(|path| {
                let known = self.search_covers.get(&path).copied();
                let ready = known.unwrap_or(false) || drawn.contains(path.as_str());
                (path, ready)
            })
            .collect::<HashMap<_, _>>();
        if covers != self.search_covers {
            self.search_covers = covers;
            self.arm_thumbnail_prefetch();
        }
    }

    /// 不在文件列表里的封面中，已经有纹理的。
    pub(in crate::shell) fn ready_covers(&self) -> HashSet<String> {
        let ready = self.search_covers.iter().filter(|(_, ready)| **ready);
        ready.map(|(path, _)| path.clone()).collect()
    }

    /// 这张封面有纹理、能画了。
    pub(in crate::shell) fn cover_ready(&self, path: &str) -> bool {
        self.search_covers.get(path).copied().unwrap_or(false)
            || self
                .each_listed_row()
                .any(|row| row.texture_ready && row.thumbnail_path.as_deref() == Some(path))
    }
}
