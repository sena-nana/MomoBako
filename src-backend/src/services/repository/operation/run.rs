//! 照登记好的一步一步做，以及退回、重做和中断后的接着做。
//!
//! 规矩：每一步先在库里记「在做」，再动磁盘，最后在同一个事务里改素材路径并记「完成」。断在哪里都只有
//! 三种情况，看磁盘就能分清：文件还在原处，就是没移；文件在新处，就是移了没记；两边都没有，就是被别人
//! 拿走了。任何一步都用「目标存在就失败」的改名，所以判断错了也只会停下，不会盖掉文件。

use super::*;

/// 往哪个方向走。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in super::super) enum Direction {
    Forward,
    Back,
}

/// 报进度的回调：做到第几步、一共几步。
pub(in super::super) type Emit<'a> = &'a mut dyn FnMut(usize, usize) -> Result<(), String>;

/// 移了却没能记下时的说法。
const UNRECORDED: &str = "文件移了，但没能记进资源库，下次打开时会补记";

/// 执行一件事里的几步要用的东西。
pub(super) struct Runner<'a, 'b> {
    pub site: &'a Site<'b>,
    pub connection: &'a mut Connection,
    pub items: &'a mut [Item],
    /// 有文件要去的位置是另一个文件的起点：每一步的记录和改名都要按先后落盘。
    reuses_places: bool,
    /// 里面有整批次序。
    orders: bool,
    /// 有没有借用临时名字的步骤，绝大多数没有。
    borrows_names: bool,
    /// 没做成的一步算什么：第一次做是没做成，重做时是仍然撤着。
    pub(super) failed: ItemState,
    pub cancellation: &'a dyn CancellationCheck,
    pub emit: Emit<'a>,
    /// 每两步之间看一眼要不要让出写锁，不让的没有。
    pub rests: Option<Rests<'a>>,
}

/// 做得久了怎么让出写锁。
#[derive(Clone, Copy)]
pub(super) struct Rests<'a> {
    pub state: &'a RepositoryState,
    pub lock: &'a OperationLock,
    pub pace: &'a Pace<'a>,
}

/// 有东西要去的位置正好是另一个的起点（互换、接龙）。
///
/// 这种次序断电以后光看磁盘分不清：起点上还有文件，可能是没移，也可能是别的文件已经接了过来。
fn reuses_places(items: &[Item]) -> bool {
    let starts = items
        .iter()
        .filter_map(|item| item.paths().map(|(from, _)| folded(from)))
        .collect::<HashSet<_>>();
    items
        .iter()
        .filter_map(Item::paths)
        .any(|(_, to)| starts.contains(&folded(to)))
}

impl<'a, 'b> Runner<'a, 'b> {
    pub(super) fn new(
        site: &'a Site<'b>,
        connection: &'a mut Connection,
        items: &'a mut [Item],
        redo: bool,
        cancellation: &'a dyn CancellationCheck,
        emit: Emit<'a>,
    ) -> Result<Self, String> {
        let reuses_places = reuses_places(items);
        let orders = items.iter().any(records::is_placement_order);
        // 之后的每次写入都等磁盘确认，互相占位置的要靠先后才分得清。
        set_durable(connection, reuses_places)?;
        Ok(Self {
            reuses_places,
            orders,
            borrows_names: items.iter().any(Item::borrows_name),
            site,
            connection,
            items,
            failed: if redo {
                ItemState::Undone
            } else {
                ItemState::Failed
            },
            cancellation,
            emit,
            rests: None,
        })
    }

    /// 往前做完。单步失败记在那一步上，其余照做；同一组的一起做、一起退，见 `group`。
    pub(super) fn forward(&mut self) -> Result<(), String> {
        let total = self.items.len();
        let mut index = 0;
        while index < total {
            self.checkpoint(index, total)?;
            if self.items[index].group.is_some() {
                let end = self.group_end(index);
                self.forward_group(index..end)?;
                index = end;
                continue;
            }
            if self.order_in_steps(index, Direction::Forward)? {
                index += 1;
                continue;
            }
            let together = self.rows_together(index, Direction::Forward);
            if together > 1 {
                let rows = (index..index + together).collect::<Vec<_>>();
                for (index, result) in self.restore_rows(&rows, Direction::Forward)? {
                    if let Err(error) = result {
                        self.fail(index, self.not_done(index), error)?;
                    }
                }
            } else if let Err(error) = self.step_forward(index) {
                self.fail(index, self.not_done(index), error)?;
            }
            index += together;
        }
        self.rescue_parked(match self.failed {
            ItemState::Undone => ItemState::Undone,
            _ => ItemState::Skipped,
        })?;
        if self.items.iter().any(Item::is_entry) {
            self.remove_empty_folders()?;
        }
        Ok(())
    }

    /// 往前做一步，做成了没有由调用方记。
    pub(super) fn step_forward(&mut self, index: usize) -> Result<(), String> {
        let item = self.items[index].clone();
        let waiting = matches!(item.state, ItemState::Pending | ItemState::Moving);
        match item.what {
            What::EmptyFolder if waiting => match item.after {
                Some(_) => self.create_folder(index),
                None => self.remove_folder(index),
            },
            What::Record if waiting => self.restore_row(index, Direction::Forward),
            What::Metadata if waiting => self.restore_values(index, Direction::Forward),
            What::File | What::Folder if waiting && item.before.is_none() => {
                self.settle_added(index)
            }
            What::File | What::Folder if waiting => self.relocate(index, Direction::Forward),
            What::File if item.state == ItemState::Done => self.repeat_lost_move(&item),
            _ => Ok(()),
        }
    }

    /// 从最后一步往回退。原位置被占的、之后又变过的留着并说明原因，其余照退；同一组的看文件回来了没有。
    pub(super) fn back(&mut self) -> Result<(), String> {
        let total = self.items.len();
        let mut end = total;
        while end > 0 {
            self.checkpoint(total - end, total)?;
            if self.items[end - 1].group.is_some() {
                let start = self.group_start(end);
                let scope: Vec<_> = (start..end).collect();
                self.back_group(start..end, &scope)?;
                end = start;
                continue;
            }
            if self.order_in_steps(end - 1, Direction::Back)? {
                end -= 1;
                continue;
            }
            let together = self.rows_together(end - 1, Direction::Back);
            if together > 1 {
                let rows = (end - together..end).rev().collect::<Vec<_>>();
                for (index, result) in self.restore_rows(&rows, Direction::Back)? {
                    if let Err(error) = result {
                        self.fail(index, ItemState::Done, error)?;
                    }
                }
            } else {
                self.step_back(end - 1)?;
            }
            end -= together;
        }
        self.rescue_parked(ItemState::Undone)?;
        self.remove_empty_folders()?;
        // 单独新建的文件夹里已经有了东西，留着，要说一声；整理路上顺手建的不用说。
        if !self.items.iter().any(Item::is_entry) {
            for index in 0..self.items.len() {
                let item = &self.items[index];
                if item.what == What::EmptyFolder && item.state == ItemState::Done {
                    let error = "里面已经有东西了，留着没有删".to_string();
                    self.fail(index, ItemState::Done, error)?;
                }
            }
        }
        Ok(())
    }

    /// 退回一步。退不了的记在那一步上，还算做着的。
    pub(super) fn step_back(&mut self, index: usize) -> Result<(), String> {
        let item = self.items[index].clone();
        if item.what == What::EmptyFolder && item.after.is_some() {
            // 新建的文件夹等里面的都搬走了再收。
            return Ok(());
        }
        // 没做过的不用退；移了没记的先补记，再和别的一样退。
        if matches!(item.state, ItemState::Pending | ItemState::Moving) {
            let arrived = match (&item.before, &item.after) {
                (Some(from), Some(to)) if item.is_entry() => {
                    self.site.whereabouts(self.connection, &item, from, to)? == Whereabouts::Arrived
                }
                (None, Some(to)) if item.is_entry() => self.site.holds(to),
                _ => false,
            };
            // 来源写没写成说不准的，照写成了退：已经是原来样子的不会再动。
            let unsure = item.state == ItemState::Moving
                && matches!(item.what, What::Metadata | What::Record);
            if unsure {
                self.items[index].state = ItemState::Undoing;
            } else if !arrived {
                return self.mark(index, ItemState::Skipped, None);
            } else if item.before.is_some() {
                self.record(index, Direction::Forward)?;
            } else {
                self.settle_added(index)?;
            }
        }
        if !matches!(
            self.items[index].state,
            ItemState::Done | ItemState::Undoing
        ) {
            return Ok(());
        }
        let outcome = match item.what {
            What::Record => self.restore_row(index, Direction::Back),
            What::Metadata => self.restore_values(index, Direction::Back),
            What::EmptyFolder => self.recreate_folder(index),
            _ => self.relocate(index, Direction::Back),
        };
        match outcome {
            Ok(()) => Ok(()),
            Err(error) => self.fail(index, ItemState::Done, error),
        }
    }

    /// 报进度，也在这里停下、让出写锁。有文件还借着临时名字时先不停，免得把临时名字留给用户看。
    fn checkpoint(&mut self, done: usize, total: usize) -> Result<(), String> {
        let parked = self.borrows_names
            && (0..self.items.len())
                .any(|index| self.items[index].state == ItemState::Done && self.is_parked(index));
        if !parked {
            self.cancellation.checkpoint()?;
        }
        // 远端来源的索引做完才一起同步。整批次序只在登记成「在做」以后、它自己的两批之间让：早了别人改了其中一件，
        // 看着就像撤销以前改的，整批都不能动了。
        if self.site.is_local() && !self.orders {
            self.rest_if_due()?;
        }
        (self.emit)(done, total)
    }

    /// 占得够久了就让出写锁。借了名字、换着位置的做到一半不能给别人看见。
    pub(super) fn rest_if_due(&self) -> Result<(), String> {
        let whole = !self.borrows_names && !self.reuses_places;
        if let (Some(rests), Some(item), true) = (self.rests, self.items.first(), whole) {
            let repo = &self.site.repo;
            (rests.pace).rest_if_due(rests.state, repo, rests.lock, &item.operation_id)?;
        }
        Ok(())
    }

    /// 这一步把文件改成了临时名字，而后面那一步还没把它接走。
    fn is_parked(&self, index: usize) -> bool {
        let item = &self.items[index];
        item.borrows_name()
            && !self.items[index + 1..]
                .iter()
                .any(|next| next.before == item.after && next.state == ItemState::Done)
    }

    pub(super) fn mark(
        &mut self,
        index: usize,
        state: ItemState,
        error: Option<String>,
    ) -> Result<(), String> {
        let item = &mut self.items[index];
        item.state = state;
        item.error = error;
        save_item(self.connection, item).map_err(db_error)
    }

    pub(super) fn fail(
        &mut self,
        index: usize,
        state: ItemState,
        error: String,
    ) -> Result<(), String> {
        let item = &self.items[index];
        log_operation(
            "warn",
            "stepFailed",
            "有一步没做成，其余照常。",
            self.site.library().repo_id(),
            serde_json::json!({
                "operationId": item.operation_id, "target": item.target,
                "before": item.before, "after": item.after, "error": error,
            }),
        );
        self.mark(index, state, Some(error))
    }

    /// 新建一层文件夹。已经有了就不归这件事管，退回时不删。
    fn create_folder(&mut self, index: usize) -> Result<(), String> {
        let item = self.items[index].clone();
        let Some(place) = &item.after else {
            return Ok(());
        };
        let path = self.site.absolute(place);
        // 上次记了「正在新建」就断了：文件夹在，说明是那时建的。
        if item.state == ItemState::Moving && path.is_dir() {
            return self.mark(index, ItemState::Done, None);
        }
        if occupied(&path) {
            return self.mark(index, ItemState::Skipped, None);
        }
        self.site.ensure_inside(&path)?;
        self.mark(index, ItemState::Moving, None)?;
        let relative = place.library_path().unwrap_or_default();
        fs::create_dir(&path).map_err(|error| format!("新建文件夹「{relative}」失败：{error}"))?;
        self.write_folder(relative)?;
        self.mark(index, ItemState::Done, None)
    }

    /// 去掉一个已经搬空的文件夹。
    fn remove_folder(&mut self, index: usize) -> Result<(), String> {
        let item = self.items[index].clone();
        let Some(place) = &item.before else {
            return Ok(());
        };
        let relative = place.library_path().unwrap_or_default();
        self.mark(index, ItemState::Moving, None)?;
        match remove_bare_folder(&self.site.absolute(place)) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("文件夹「{relative}」去不掉：{error}")),
        }
        forget_directory_tree(self.connection, self.site.library(), relative).map_err(db_error)?;
        self.mark(index, ItemState::Done, None)
    }

    /// 退回时把去掉的文件夹建回来。
    fn recreate_folder(&mut self, index: usize) -> Result<(), String> {
        let Some(place) = self.items[index].before.clone() else {
            return Ok(());
        };
        self.mark(index, ItemState::Undoing, None)?;
        fs::create_dir_all(self.site.absolute(&place)).map_err(io_error)?;
        self.write_folder(place.library_path().unwrap_or_default())?;
        self.mark(index, ItemState::Undone, None)
    }

    fn write_folder(&mut self, folder: &str) -> Result<(), String> {
        let tx = self.connection.transaction().map_err(db_error)?;
        write_folder_record(&tx, self.site.library(), &self.site.root, folder)?;
        tx.commit().map_err(db_error)
    }

    /// 收进来的一项：文件先在别处写完整才改成正式名字，所以在就是收好了，不在就是没收成。
    fn settle_added(&mut self, index: usize) -> Result<(), String> {
        let here = self.items[index]
            .after
            .as_ref()
            .is_some_and(|place| self.site.holds(place));
        if !here {
            return self.mark(index, ItemState::Skipped, None);
        }
        note_added(self.site, self.connection, &mut self.items[index], None)
    }

    /// 移动一个文件或文件夹：记录、动磁盘、改库。上次已经移到了的只补库。
    fn relocate(&mut self, index: usize, direction: Direction) -> Result<(), String> {
        if direction == Direction::Back && self.items[index].before.is_none() {
            // 撤「收进来」是移到回收站，不是彻底删。
            self.items[index].before = Some(Place::trash());
        }
        let item = self.items[index].clone();
        let (from, to) = ends(&item, direction)?;
        let started = match direction {
            Direction::Forward => ItemState::Moving,
            Direction::Back => ItemState::Undoing,
        };
        // 退回一件做完的事时，「完成」就是没开始退，不用猜上次断在哪。
        if item.state != ItemState::Done
            && self.site.whereabouts(self.connection, &item, &from, &to)? == Whereabouts::Arrived
        {
            let Err(error) = self.record(index, direction) else {
                return Ok(());
            };
            // 文件已经到了，不能算没做成：留着「在做」，下次再补记。
            log_operation(
                "error",
                "settleFailed",
                "上次断在移动以后，还是没能记进资源库，下次再补记。",
                self.site.library().repo_id(),
                serde_json::json!({ "from": from, "to": to, "error": error }),
            );
            return self.mark(index, started, Some(UNRECORDED.to_string()));
        }
        self.site.check_unchanged(self.connection, &item, &from)?;
        if direction == Direction::Forward {
            self.note_put_back(index, &from)?;
        }
        let (_, to) = ends(&self.items[index], direction)?;
        let to = self.settle_target(index, direction, to)?;
        self.mark(index, started, None)?;
        #[cfg(test)]
        test_support::operation_crash_point("recorded");
        if self.site.is_local() {
            self.prepare_parent(&from, &to, direction)?;
        }
        self.site.relocate(&from, &to)?;
        if self.reuses_places && self.site.is_local() {
            flush_folders(&self.site.absolute(&from), &self.site.absolute(&to));
        }
        #[cfg(test)]
        test_support::operation_crash_point("moved");
        let Err(error) = self.record(index, direction) else {
            return Ok(());
        };
        // 库里没记上就把文件放回去。放不回去也不要紧：这一步还停在「在做」，下次按磁盘补记。
        let revert = self
            .site
            .relocate(&to, &from)
            .and_then(|()| self.site.note_in_trash(&item, &to, &from));
        if let Err(revert) = revert {
            log_operation(
                "error",
                "revertFailed",
                "文件移了但没有记进资源库，也没能放回原处，下次打开时会补记。",
                self.site.library().repo_id(),
                serde_json::json!({
                    "from": from, "to": to, "error": error, "revert": revert,
                }),
            );
            self.items[index].error = Some(UNRECORDED.to_string());
            return Ok(());
        }
        Err(format!("没能记进资源库，文件已放回原处：{error}"))
    }

    /// 从回收站放回以前记下它现在的样子，和收进来的一样：撤的时候只收没变过的。动手前记，断在半路也有。
    fn note_put_back(&mut self, index: usize, from: &Place) -> Result<(), String> {
        let item = &mut self.items[index];
        if !matches!(from, Place::Trash { .. }) {
            return Ok(());
        }
        if item.what == What::Folder && load_contents(self.connection, item)?.is_none() {
            let contents = contents_of(&self.site.absolute(from));
            save_contents(self.connection, item, &contents)?;
        }
        if let Some(Place::Path { stamp, .. }) = &mut item.after {
            if stamp.is_none() {
                *stamp = self.site.stamp_of(item.what, from);
            }
        }
        Ok(())
    }

    /// 核对终点是空的。进回收站的每次都另定一个没用过的位置；从回收站出来的，原来的文件夹改了名、挪了位置
    /// 就跟过去。
    fn settle_target(
        &mut self,
        index: usize,
        direction: Direction,
        mut to: Place,
    ) -> Result<Place, String> {
        let item = &mut self.items[index];
        let (from, _) = ends(item, direction)?;
        let end = |item: &mut Item, place: &Place| match direction {
            Direction::Forward => item.after = Some(place.clone()),
            Direction::Back => item.before = Some(place.clone()),
        };
        if let Place::Trash { .. } = to {
            let place = self.site.free_trash_place(self.connection, item, &from)?;
            end(item, &place);
            return Ok(place);
        }
        if let (Place::Trash { folder_id, .. }, Place::Path { path, .. }) = (&from, &mut to) {
            *path = self
                .site
                .home_now(self.connection, folder_id.as_deref(), path)?;
            end(item, &to);
        }
        if self.site.holds(&to) {
            return Err(match direction {
                Direction::Forward => TARGET_TAKEN,
                Direction::Back => "原来的位置已有同名文件",
            }
            .to_string());
        }
        Ok(to)
    }

    /// 终点的上级文件夹可能已经被删了。往前做时要用的文件夹都单独登记过，不在就是真的没了。
    fn prepare_parent(
        &mut self,
        from: &Place,
        to: &Place,
        direction: Direction,
    ) -> Result<(), String> {
        let returns = matches!(from, Place::Trash { .. })
            || direction == Direction::Back
            || self.failed == ItemState::Undone;
        let absolute = self.site.absolute(to);
        let Some(parent) = absolute.parent().filter(|parent| !parent.exists()) else {
            return Ok(());
        };
        match to {
            Place::Trash { .. } => fs::create_dir_all(parent).map_err(io_error),
            _ if returns => {
                fs::create_dir_all(parent).map_err(io_error)?;
                let folder = parent_relative_path(to.library_path().unwrap_or_default());
                self.write_folder(&folder)
            }
            _ => Ok(()),
        }
    }

    /// 在一个事务里改素材路径并记这一步的结果。
    fn record(&mut self, index: usize, direction: Direction) -> Result<(), String> {
        let mut item = self.items[index].clone();
        let (from, to) = ends(&item, direction)?;
        item.state = match direction {
            Direction::Forward => ItemState::Done,
            Direction::Back => ItemState::Undone,
        };
        item.error = None;
        let tx = self.connection.transaction().map_err(db_error)?;
        self.site.record(&tx, &item, &from, &to)?;
        self.site.note_returned_folder(&tx, &mut item, &from, &to)?;
        save_item(&tx, &item).map_err(db_error)?;
        tx.commit().map_err(db_error)?;
        self.items[index] = item;
        Ok(())
    }

    /// 没做成的一步算什么。登记了「在做」、来源写没写成说不准的，留着下次再收，不能当成没动过。
    fn not_done(&self, index: usize) -> ItemState {
        let item = &self.items[index];
        let unsure = item.state == ItemState::Moving
            && !self.site.is_local()
            && matches!(item.what, What::Metadata | What::Record);
        match unsure {
            true => ItemState::Moving,
            false => self.failed,
        }
    }

    /// 改一个素材的元数据，不动文件。
    fn restore_values(&mut self, index: usize, direction: Direction) -> Result<(), String> {
        let item = self.landed(index, direction);
        metadata::restore(self.site, self.connection, &item, direction)?;
        self.items[index] = item;
        #[cfg(test)]
        test_support::operation_crash_point("restored");
        Ok(())
    }

    /// 这一项朝这个方向走完的样子。
    fn landed(&self, index: usize, direction: Direction) -> Item {
        let state = match direction {
            Direction::Forward => ItemState::Done,
            Direction::Back => ItemState::Undone,
        };
        Item {
            state,
            error: None,
            ..self.items[index].clone()
        }
    }

    /// 从第 `index` 项起朝这个方向，有几项一起走。挂载的资源库整份写回来源，连着的几行一起走、只写一次；
    /// 本地的、同一组的和整批次序一项一项来。
    fn rows_together(&self, index: usize, direction: Direction) -> usize {
        let states = match direction {
            Direction::Forward => [ItemState::Pending, ItemState::Moving],
            Direction::Back => [ItemState::Done, ItemState::Undoing],
        };
        let joins = |item: &&Item| {
            item.what == What::Record
                && item.group.is_none()
                && states.contains(&item.state)
                && !records::is_elsewhere(item)
                && !records::is_placement_order(item)
        };
        if self.site.is_local() || !joins(&&self.items[index]) {
            return 1;
        }
        1 + match direction {
            Direction::Forward => self.items[index + 1..].iter().take_while(joins).count(),
            Direction::Back => self.items[..index].iter().rev().take_while(joins).count(),
        }
    }

    /// 库里的几行照 `indexes` 的先后一起走，交回每一项成没成；没走成的由调用方记。
    fn restore_rows(
        &mut self,
        indexes: &[usize],
        direction: Direction,
    ) -> Result<Vec<(usize, Result<(), String>)>, String> {
        let items = indexes.iter().map(|index| self.landed(*index, direction));
        let items = items.collect::<Vec<_>>();
        let results = records::restore(self.site, self.connection, &items, direction)?;
        let mut outcomes = Vec::new();
        for ((index, item), result) in indexes.iter().zip(items).zip(results) {
            if result.is_ok() {
                self.items[*index] = item;
            }
            outcomes.push((*index, result));
        }
        #[cfg(test)]
        test_support::operation_crash_point("restored");
        Ok(outcomes)
    }

    /// 库里的一行。存在本机登记库里的和资源库的库提交不到一起，先记「在做」；断在中间的再来一次，已经改过的
    /// 只补记。这台电脑上没有的跳过，不算没做成。
    fn restore_row(&mut self, index: usize, direction: Direction) -> Result<(), String> {
        if records::is_elsewhere(&self.items[index]) {
            let (started, absent) = match direction {
                Direction::Forward => (ItemState::Moving, ItemState::Skipped),
                Direction::Back => (ItemState::Undoing, ItemState::Undone),
            };
            if !records::exists(self.site, self.connection, &self.items[index])? {
                return self.mark(index, absent, None);
            }
            self.mark(index, started, None)?;
            #[cfg(test)]
            test_support::operation_crash_point("recorded");
        }
        let results = self.restore_rows(&[index], direction)?;
        results.into_iter().try_for_each(|(_, result)| result)
    }

    /// 记着完成、文件却还在原处：断电时记录落了盘，改名没落盘。素材路径已经是新的，把文件补移过去。
    /// 换位置时后面的步骤会让出终点、占上起点，所以要确认素材就该在终点，而且起点的正是这个文件。
    fn repeat_lost_move(&mut self, item: &Item) -> Result<(), String> {
        let (Some(from), Some(to)) = (&item.before, &item.after) else {
            return Ok(());
        };
        if !self.site.is_local() || self.site.holds(to) || !self.site.holds(from) {
            return Ok(());
        }
        let Some(target) = to.library_path() else {
            return Ok(());
        };
        let recorded =
            asset_id_at(self.connection, self.site.library(), target).map_err(db_error)?;
        if recorded.as_deref() != Some(item.target.as_str())
            || !self.site.matches_record(self.connection, item, from)?
        {
            return Ok(());
        }
        if let Some(parent) = self.site.absolute(to).parent() {
            fs::create_dir_all(parent).map_err(io_error)?;
        }
        self.site.relocate(from, to)
    }

    /// 借了临时名字却没走到终点的文件，放回原处；原处也被占了就在旁边起个带序号的名字，不把临时名字留给用户。
    /// `returned` 是回到原处以后这一步算什么：前进时等于没移，退回时是退回了。
    fn rescue_parked(&mut self, returned: ItemState) -> Result<(), String> {
        if !self.borrows_names {
            return Ok(());
        }
        for index in 0..self.items.len() {
            let item = self.items[index].clone();
            if item.state != ItemState::Done || !self.is_parked(index) {
                continue;
            }
            let (Some(from), Some((original, _))) = (item.before.clone(), item.paths()) else {
                continue;
            };
            let Some(place) = self.place_beside(&item, original)? else {
                continue;
            };
            let home = place == from;
            let error = (!home).then(|| {
                format!(
                    "原来的位置和新位置都有别的文件，现在在「{}」",
                    place.library_path().unwrap_or_default()
                )
            });
            if !home {
                self.items[index].after = Some(place);
            }
            self.mark(index, if home { returned } else { ItemState::Done }, error)?;
        }
        Ok(())
    }

    /// 把停在临时名字上的文件移到原处，或者原处旁边第一个空着的名字。
    fn place_beside(&mut self, item: &Item, original: &str) -> Result<Option<Place>, String> {
        let Some(parked) = &item.after else {
            return Ok(None);
        };
        let file = Path::new(original);
        let stem = file
            .file_stem()
            .map(|stem| stem.to_string_lossy().to_string())
            .unwrap_or_default();
        let extension = file
            .extension()
            .map(|item| format!(".{}", item.to_string_lossy()))
            .unwrap_or_default();
        let folder = parent_relative_path(original);
        let names =
            std::iter::once(original.to_string()).chain((2..1000).map(|number| {
                join_relative_path(&folder, &format!("{stem} ({number}){extension}"))
            }));
        for name in names {
            let place = Place::path(name);
            if self.site.holds(&place) {
                continue;
            }
            if let Err(error) = self.site.relocate(parked, &place) {
                // 查过以后才被占的，换下一个名字。
                if self.site.holds(&place) && self.site.holds(parked) {
                    continue;
                }
                log_operation(
                    "error",
                    "parkedFileStuck",
                    "借用临时名字的文件没能换回来。",
                    self.site.library().repo_id(),
                    serde_json::json!({ "path": parked, "error": error }),
                );
                return Ok(None);
            }
            let tx = self.connection.transaction().map_err(db_error)?;
            self.site.record(&tx, item, parked, &place)?;
            tx.commit().map_err(db_error)?;
            return Ok(Some(place));
        }
        Ok(None)
    }

    /// 删掉这件事新建、现在空着的文件夹，从最里层删起。里面只剩系统自己写的文件也算空的，有别的东西就留着。
    fn remove_empty_folders(&mut self) -> Result<(), String> {
        for index in (0..self.items.len()).rev() {
            let item = self.items[index].clone();
            let (What::EmptyFolder, Some(place)) = (item.what, &item.after) else {
                continue;
            };
            match item.state {
                ItemState::Done | ItemState::Moving | ItemState::Undoing => {
                    match remove_bare_folder(&self.site.absolute(place)) {
                        Ok(()) => {}
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                        // 不是空的，留着。
                        Err(_) => continue,
                    }
                    forget_directory_tree(
                        self.connection,
                        self.site.library(),
                        place.library_path().unwrap_or_default(),
                    )
                    .map_err(db_error)?;
                    self.mark(index, ItemState::Undone, None)?;
                }
                ItemState::Pending => self.mark(index, ItemState::Skipped, None)?,
                _ => {}
            }
        }
        Ok(())
    }
}

/// 按方向给出起点和终点。
fn ends(item: &Item, direction: Direction) -> Result<(Place, Place), String> {
    match (&item.before, &item.after, direction) {
        (Some(from), Some(to), Direction::Forward) => Ok((from.clone(), to.clone())),
        (Some(to), Some(from), Direction::Back) => Ok((from.clone(), to.clone())),
        _ => Err("操作记录里少了位置，没有动它".to_string()),
    }
}

/// 收进来的东西已经在了：记下它的编号和里面各样的大小、修改时间，撤销前要核对。
///
/// `placed` 是收的时候一个个报过来的（见 [`Operation::placed`]），有就只认它们，收的途中别人放进去的不算；
/// 没有就看现在里面有什么。
pub(super) fn note_added(
    site: &Site<'_>,
    connection: &Connection,
    item: &mut Item,
    placed: Option<Contents>,
) -> Result<(), String> {
    let Some(Place::Path { path, stamp }) = item.after.clone() else {
        return Ok(());
    };
    let is_folder = item.what == What::Folder;
    item.target = site.target_at(connection, &path, is_folder)?;
    let absolute = site.root.join(&path);
    if is_folder {
        let contents = match placed {
            Some(placed) => placed,
            None => {
                let mut contents = contents_of(&absolute);
                // 断电以前报过一部分的，那些以当时的为准。
                contents.extend(load_contents(connection, item)?.unwrap_or_default());
                contents
            }
        };
        save_contents(connection, item, &contents)?;
    } else if stamp.is_none() {
        item.after = Some(Place::Path {
            stamp: Some(file_stamp(&absolute)?),
            path,
        });
    }
    item.state = ItemState::Done;
    item.error = None;
    save_item(connection, item).map_err(db_error)
}

/// 之后的写入要不要等磁盘确认。登记一件新事时要等，平时不等：断电丢掉的几条状态靠磁盘上的实际情况补。
pub(in super::super) fn set_durable(connection: &Connection, durable: bool) -> Result<(), String> {
    let level = if durable { "FULL" } else { "NORMAL" };
    connection
        .pragma_update(None, "synchronous", level)
        .map_err(db_error)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(from: &str, to: &str) -> Item {
        Item::new(
            What::File,
            "a",
            Some(Place::path(from)),
            Some(Place::path(to)),
        )
    }

    /// 互换和接龙认得出来；普通移动和新建文件夹不算，不必每步都等磁盘。
    #[test]
    fn steps_that_reuse_places_wait_for_the_disk() {
        let folder = Item::new(What::EmptyFolder, "", None, Some(Place::path("音乐")));
        assert!(!reuses_places(&[folder, step("a.txt", "音乐/a.txt")]));
        assert!(reuses_places(&[
            step("B.txt", "c.txt"),
            step("a.txt", "b.txt")
        ]));

        let connection = Connection::open_in_memory().expect("库");
        set_durable(&connection, true).expect("设置");
        let level = connection
            .pragma_query_value(None, "synchronous", |row| row.get::<_, i64>(0))
            .expect("读回");
        assert_eq!(level, 2);
    }
}
