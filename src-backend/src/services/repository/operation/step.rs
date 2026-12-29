//! 把一份素材有的东西接到另一份上、自己进回收站：接过去的和要进回收站的一起登记，要么都有要么都没有。

use super::handle::Operation;
use super::*;

impl Operation<'_> {
    /// 在一个事务里做 `change`（改 `asset_id` 的元数据、报给 [`Touched`] 的几行），并登记 `paths` 进回收站，再照着移。
    ///
    /// 断在事务以前，什么都没动；断在以后，恢复时接着把文件移完。有一个文件移不进去，这一步整个退回，交回原因，
    /// 这件事里别的步骤不受影响。只有本地资源库有这个回收站。
    pub(in super::super) fn hand_over(
        &mut self,
        asset_id: &str,
        paths: &[String],
        change: impl FnOnce(&Transaction<'_>, &mut Touched<'_>) -> Result<(), String>,
    ) -> Result<(), String> {
        let mut moves = Vec::with_capacity(paths.len());
        for path in paths {
            let target = self.site.target_at(&self.connection, path, false)?;
            let (from, to) = (Some(Place::path(path)), Some(Place::trash()));
            moves.push(Item::new(What::File, target, from, to));
        }
        let start = self.items.len();
        // 移文件以前，要移哪几个得已经在磁盘上。
        set_durable(&self.connection, true)?;
        let registered = self.change_and_register(Some(asset_id), moves, change);
        set_durable(&self.connection, false)?;
        registered?;

        let mut items = self.items.split_off(start);
        let mut quiet = |_: usize, _: usize| Ok(());
        let moved = self.run_items(&mut items, Direction::Forward, &mut quiet);
        let stuck = items.iter().find(|item| item.state != ItemState::Done);
        let problem = match (moved, stuck) {
            (Ok(()), None) => None,
            (Err(error), _) => Some(error),
            (_, Some(item)) => Some(item.error.clone().unwrap_or_else(|| "没有做成".to_string())),
        };
        let Some(problem) = problem else {
            self.items.append(&mut items);
            return Ok(());
        };
        let returned = self.run_items(&mut items, Direction::Back, &mut quiet);
        // 退回去的当没有做过，免得以后被当成撤销了的重做一遍。
        for item in &mut items {
            if matches!(item.state, ItemState::Undone | ItemState::Failed) {
                item.state = ItemState::Skipped;
                save_item(&self.connection, item).map_err(db_error)?;
            }
        }
        self.items.append(&mut items);
        returned?;
        self.state().sync_repository(SyncRequest {
            repo_id: self.site.repo.summary.repo_id.clone(),
        })?;
        Err(problem)
    }

    fn run_items(
        &mut self,
        items: &mut [Item],
        direction: Direction,
        emit: run::Emit<'_>,
    ) -> Result<(), String> {
        let connection = &mut self.connection;
        let mut runner = Runner::new(&self.site, connection, items, false, &NeverCancelled, emit)?;
        match direction {
            Direction::Forward => runner.forward(),
            Direction::Back => runner.back(),
        }
    }
}
