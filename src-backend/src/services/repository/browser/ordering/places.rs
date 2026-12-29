//! 手动次序：一个合集或文件夹里排过的素材各是第几个。

use super::*;

/// 排过的各在第几。搜索结果按编号找，目录里的条目还没有编号，按路径找。
#[derive(Debug, Default)]
pub(super) struct Places {
    by_asset: HashMap<String, u64>,
    by_path: HashMap<String, u64>,
}

impl Places {
    /// 不在哪个合集或文件夹里时没有手动次序可言，报错。
    pub(super) fn load(
        connection: &Connection,
        repo_id: &LibraryKey,
        container: Option<&Container<'_>>,
    ) -> Result<Self, String> {
        let container = container.ok_or("手动次序只能在一个合集或文件夹里用")?;
        let placed = collections::places(connection, repo_id, container).map_err(db_error)?;
        let mut places = Self::default();
        for (at, (asset_id, path)) in placed.into_iter().enumerate() {
            places.by_asset.insert(asset_id, at as u64);
            places.by_path.insert(path, at as u64);
        }
        Ok(places)
    }

    pub(super) fn of<T: SortableEntry>(&self, entry: &T) -> Option<u64> {
        let place = match entry.asset_id() {
            Some(asset_id) => self.by_asset.get(asset_id),
            None => self.by_path.get(entry.path()),
        };
        place.copied()
    }
}
