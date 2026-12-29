//! 把一份素材有的东西接到另一份上、自己进回收站：接过去的和要进回收站的一起登记成一组，要么都有要么都没有。

use super::handle::Operation;
use super::*;

impl Operation<'_> {
    /// 在一个事务里做 `change`（改 `kept` 的元数据、报给 [`Touched`] 的几行），并登记 `moves` 进回收站，再照着移。
    /// `moves` 每一个是路径和核对时的大小、修改时间。
    ///
    /// 断在事务以前，什么都没动；断在以后，恢复时核对过整组再接着移。有一个文件移不进去，这一组整个退回，交回原因，
    /// 这件事里别的不受影响。只有本地资源库有这个回收站。
    pub(in super::super) fn hand_over(
        &mut self,
        kept: Kept,
        moves: &[(String, Stamp)],
        change: impl FnOnce(&Transaction<'_>, &mut Touched<'_>) -> Result<(), String>,
    ) -> Result<(), String> {
        let mut steps = Vec::with_capacity(moves.len());
        for (path, stamp) in moves {
            let target = self.site.target_at(&self.connection, path, false)?;
            let from = Place::Path {
                path: path.clone(),
                stamp: Some(stamp.clone()),
            };
            let to = Place::trash();
            steps.push(Item::new(What::File, target, Some(from), Some(to)));
        }
        let start = self.items.len();
        // 移文件以前，要移哪几个得已经在磁盘上。
        set_durable(&self.connection, true)?;
        let registered = self.change_and_register(Some(kept), steps, change);
        set_durable(&self.connection, false)?;
        registered?;

        let mut items = self.items.split_off(start);
        let mut quiet = |_: usize, _: usize| Ok(());
        let ran = Runner::new(
            &self.site,
            &mut self.connection,
            &mut items,
            false,
            &NeverCancelled,
            &mut quiet,
        )
        .and_then(|mut runner| runner.forward());
        let failed = items.iter().find(|item| item.state == ItemState::Failed);
        let problem = failed.map(|item| item.error.clone().unwrap_or_default());
        self.items.append(&mut items);
        ran?;
        match problem {
            Some(problem) => {
                // 移走又放回来的要重新扫，攒到最后扫一次。
                self.put_back = true;
                Err(problem)
            }
            None => Ok(()),
        }
    }
}
