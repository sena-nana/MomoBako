//! 照计划移动文件，以及中断后的继续和退回。
//!
//! 规矩：每一步先在库里记「移动中」，再动磁盘，最后在同一个事务里改素材路径并记「完成」。断在哪里都只有
//! 三种情况，看磁盘就能分清：文件还在原处，就是没移；文件在新处，就是移了没记；两边都没有，就是被别人
//! 拿走了。任何一步都用「目标存在就失败」的改名，所以判断错了也只会停下，不会盖掉文件。

use super::disk::{
    file_stamp, flush_folders, folded, occupied, occupied_as_spelled, rename_without_replacing,
    same_content,
};
use super::plan::{arrange, is_temporary, Relocation};
use super::store::{
    load_plan_status, load_steps, load_unsettled_moves, reuses_places, save_plan, set_plan_status,
    set_step, set_step_target, wait_for_disk, Step, StepStatus,
};
use super::template::Template;
use super::*;

/// 报进度的回调。
type Emit<'a> = &'a mut dyn FnMut(OrganizeProgress) -> Result<(), String>;

/// 往哪个方向走。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Direction {
    Forward,
    Back,
}

/// 用户确认以后执行：重新核对，存好计划，逐步移动。
///
/// 预览以后文件或磁盘可能变了，所以在写锁里重算一遍，只移动结果和确认时一样的，其余报告原因。
pub(in super::super) fn run_organize(
    state: &RepositoryState,
    request: OrganizeRunRequest,
    cancellation: &dyn CancellationCheck,
    emit: Emit<'_>,
) -> Result<OrganizeResult, String> {
    if request.items.is_empty() {
        return Err("没有要移动的文件".to_string());
    }
    let (repo, mut connection) = open_organizable(state, &request.repo_id)?;
    let template = Template::parse(&request.template)?;
    let paths = request
        .items
        .iter()
        .map(|item| item.path.clone())
        .collect::<Vec<_>>();
    // 文件夹的大小写以磁盘和这一批的先后为准，和预览时可能不同，所以新位置不分大小写地比。
    let confirmed = request
        .items
        .iter()
        .map(|item| (item.path.as_str(), item))
        .collect::<HashMap<_, _>>();
    let mut moves = Vec::new();
    let mut failures = Vec::new();
    for item in preview::preview_items(
        &repo,
        &connection,
        &template,
        &paths,
        &AssetKinds::load(state),
    )? {
        let wanted = confirmed.get(item.path.as_str());
        let changed = wanted.is_none_or(|wanted| {
            (wanted.size_bytes, &wanted.modified_at) != (item.size_bytes, &item.modified_at)
        });
        let error = match (&item.to_path, item.status) {
            (_, OrganizePreviewStatus::Conflict) => item.reason.clone().unwrap_or_default(),
            (_, OrganizePreviewStatus::Unchanged) => continue,
            _ if changed => "文件在预览以后变了，没有移动".to_string(),
            (Some(to), OrganizePreviewStatus::Move)
                if wanted.is_some_and(|wanted| folded(&wanted.to_path) == folded(to)) =>
            {
                moves.push((item.path.clone(), to.clone()));
                continue;
            }
            _ => "新位置在预览以后变了，没有移动".to_string(),
        };
        failures.push(FileRenameFailure {
            path: item.path,
            error,
        });
    }
    let moves = with_asset_ids(&connection, &request.repo_id, moves)?;
    let plan_id = format!("organize-{}", unique_suffix(&request.repo_id));
    let steps = arrange(Path::new(&repo.summary.path), &plan_id[9..17], moves);
    if steps.is_empty() {
        log_failures(&request.repo_id, &failures);
        return Ok(OrganizeResult {
            repo_id: request.repo_id,
            plan_id,
            status: OrganizePlanStatus::Undone,
            moved: Vec::new(),
            failures,
        });
    }
    save_plan(
        &mut connection,
        &request.repo_id,
        &plan_id,
        &request.template,
        &steps,
    )?;
    log_organize(
        "info",
        "planSaved",
        "整理计划已存好，开始移动。",
        &request.repo_id,
        serde_json::json!({ "planId": plan_id, "steps": steps.len() }),
    );
    let mut result = Runner::new(&repo, &mut connection, plan_id, cancellation, emit)?.forward()?;
    failures.append(&mut result.failures);
    result.failures = failures;
    log_failures(&result.repo_id, &result.failures);
    Ok(result)
}

/// 对存着的计划做「继续」或「退回」。停在退回中的计划只能接着退回。
pub(in super::super) fn run_organize_plan(
    state: &RepositoryState,
    request: OrganizePlanRequest,
    cancellation: &dyn CancellationCheck,
    emit: Emit<'_>,
) -> Result<OrganizeResult, String> {
    let (repo, mut connection) = open_organizable(state, &request.repo_id)?;
    let status = load_plan_status(&connection, &request.repo_id, &request.plan_id)?;
    let back = match (status, request.action) {
        (OrganizePlanStatus::Undone, _) => return Err("这次整理已经退回了".to_string()),
        (OrganizePlanStatus::Done, OrganizePlanAction::Continue) => {
            return Err("这次整理已经做完了".to_string())
        }
        (OrganizePlanStatus::Undoing, _) | (_, OrganizePlanAction::Undo) => true,
        (OrganizePlanStatus::Running, OrganizePlanAction::Continue) => false,
    };
    let runner = Runner::new(&repo, &mut connection, request.plan_id, cancellation, emit)?;
    let result = if back {
        runner.back()?
    } else {
        runner.forward()?
    };
    log_failures(&result.repo_id, &result.failures);
    Ok(result)
}

/// 同步索引以前先把上次断掉的那一步补记上。
///
/// 移了没记的文件，同步会当成「旧的删了、来了个新的」，标签、播放集就跟不过来了。这里只改库，不动磁盘。
pub(in super::super) fn settle_interrupted_steps(
    tx: &Transaction<'_>,
    repo: &RepositoryRecord,
) -> Result<(), String> {
    if !repository_supports_local_root_access(repo) {
        return Ok(());
    }
    let repo_id = &repo.summary.repo_id;
    let root = Path::new(&repo.summary.path);
    for step in load_unsettled_moves(tx, repo_id)? {
        let back = step.status == StepStatus::Undoing;
        let (from, to, status) = if back {
            (&step.to, &step.from, StepStatus::Undone)
        } else {
            (&step.from, &step.to, StepStatus::Done)
        };
        if whereabouts(tx, root, &step, from, to)? == Whereabouts::Arrived {
            record_location(tx, repo_id, root, &step.asset_id, from, to)?;
            set_step(tx, &step, status, None).map_err(db_error)?;
            log_organize(
                "warn",
                "interruptedStepSettled",
                "上次整理断在移动以后，已补记文件的新位置。",
                repo_id,
                serde_json::json!({ "planId": step.plan_id, "from": from, "to": to }),
            );
        }
    }
    Ok(())
}

/// 执行一份计划要用的东西。
struct Runner<'a> {
    repo_id: String,
    root: PathBuf,
    /// 解开链接以后的根目录，核对目标在不在资源库里面。整份计划只解一次。
    canonical_root: PathBuf,
    connection: &'a mut Connection,
    plan_id: String,
    steps: Vec<Step>,
    /// 有文件要去的位置是另一个文件的起点：每一步的记录和改名都要按先后落盘。
    reuses_places: bool,
    /// 计划里有没有借用临时名字的步骤，绝大多数没有。
    borrows_names: bool,
    cancellation: &'a dyn CancellationCheck,
    emit: Emit<'a>,
}

impl<'a> Runner<'a> {
    fn new(
        repo: &RepositoryRecord,
        connection: &'a mut Connection,
        plan_id: String,
        cancellation: &'a dyn CancellationCheck,
        emit: Emit<'a>,
    ) -> Result<Self, String> {
        let steps = load_steps(connection, &plan_id)?;
        let reuses_places = reuses_places(&steps);
        if reuses_places {
            wait_for_disk(connection)?;
        }
        Ok(Self {
            reuses_places,
            repo_id: repo.summary.repo_id.clone(),
            canonical_root: Path::new(&repo.summary.path)
                .canonicalize()
                .map_err(io_error)?,
            root: PathBuf::from(&repo.summary.path),
            connection,
            plan_id,
            borrows_names: steps.iter().any(|step| is_temporary(&step.to)),
            steps,
            cancellation,
            emit,
        })
    }

    /// 往前做完。单步失败记在那一步上，其余照做。
    fn forward(mut self) -> Result<OrganizeResult, String> {
        let total = self.steps.len();
        for index in 0..total {
            self.checkpoint(index, total, "正在移动文件")?;
            let step = self.steps[index].clone();
            let outcome = match (step.is_folder(), step.status) {
                (true, StepStatus::Pending | StepStatus::Moving) => self.create_folder(index),
                (false, StepStatus::Pending | StepStatus::Moving) => {
                    self.relocate(index, Direction::Forward)
                }
                (false, StepStatus::Done) => self.repeat_lost_move(&step),
                _ => Ok(()),
            };
            if let Err(error) = outcome {
                self.fail(index, StepStatus::Failed, error)?;
            }
        }
        self.rescue_parked(StepStatus::Skipped)?;
        self.remove_empty_folders()?;
        self.finish(OrganizePlanStatus::Done, Direction::Forward)
    }

    /// 从最后一步往回退。原位置被占的留在新位置，报冲突；全部退回才算「已退回」，否则以后还能再退。
    fn back(mut self) -> Result<OrganizeResult, String> {
        set_plan_status(self.connection, &self.plan_id, OrganizePlanStatus::Undoing)?;
        let total = self.steps.len();
        for (done, index) in (0..total).rev().enumerate() {
            self.checkpoint(done, total, "正在退回文件")?;
            let step = self.steps[index].clone();
            if step.is_folder() {
                continue;
            }
            // 没移过的不用退；移了没记的先补记，再和别的一样退。
            if matches!(step.status, StepStatus::Pending | StepStatus::Moving) {
                let here = whereabouts(self.connection, &self.root, &step, &step.from, &step.to)?;
                if here != Whereabouts::Arrived {
                    self.mark(index, StepStatus::Skipped, None)?;
                    continue;
                }
                self.record(index, Direction::Forward)?;
            }
            if matches!(
                self.steps[index].status,
                StepStatus::Done | StepStatus::Undoing
            ) {
                if let Err(error) = self.relocate(index, Direction::Back) {
                    self.fail(index, StepStatus::Done, error)?;
                }
            }
        }
        self.rescue_parked(StepStatus::Undone)?;
        self.remove_empty_folders()?;
        let left = self
            .steps
            .iter()
            .any(|step| !step.is_folder() && step.status == StepStatus::Done);
        let status = if left {
            OrganizePlanStatus::Done
        } else {
            OrganizePlanStatus::Undone
        };
        self.finish(status, Direction::Back)
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.root.join(relative)
    }

    /// 报进度，也在这里停下。有文件还借着临时名字时先不停，免得把临时名字留给用户看。
    fn checkpoint(&mut self, done: usize, total: usize, label: &str) -> Result<(), String> {
        let parked = self.borrows_names
            && self
                .steps
                .iter()
                .any(|step| step.status == StepStatus::Done && self.is_parked(step));
        if !parked {
            self.cancellation.checkpoint()?;
        }
        (self.emit)(OrganizeProgress {
            phase: "organize".to_string(),
            label: label.to_string(),
            current: done,
            total,
            percent: done as f32 * 100.0 / total.max(1) as f32,
        })
    }

    /// 这一步把文件改成了临时名字，而后面那一步还没把它接走。
    fn is_parked(&self, step: &Step) -> bool {
        is_temporary(&step.to)
            && !self.steps[step.index as usize + 1..]
                .iter()
                .any(|next| next.from == step.to && next.status == StepStatus::Done)
    }

    fn mark(
        &mut self,
        index: usize,
        status: StepStatus,
        error: Option<String>,
    ) -> Result<(), String> {
        set_step(
            self.connection,
            &self.steps[index],
            status,
            error.as_deref(),
        )
        .map_err(db_error)?;
        self.steps[index].status = status;
        self.steps[index].error = error;
        Ok(())
    }

    fn fail(&mut self, index: usize, status: StepStatus, error: String) -> Result<(), String> {
        let step = &self.steps[index];
        log_organize(
            "warn",
            "stepFailed",
            "整理时有一步没做成，其余照常。",
            &self.repo_id,
            serde_json::json!({
                "planId": self.plan_id, "from": step.from, "to": step.to, "error": error,
            }),
        );
        self.mark(index, status, Some(error))
    }

    /// 新建一层文件夹。已经有了就不归这次整理管，退回时不删。
    fn create_folder(&mut self, index: usize) -> Result<(), String> {
        let step = self.steps[index].clone();
        let path = self.path(&step.to);
        // 上次记了「正在新建」就断了：文件夹在，说明是那时建的。
        if step.status == StepStatus::Moving && path.is_dir() {
            return self.mark(index, StepStatus::Done, None);
        }
        if occupied(&path) {
            return self.mark(index, StepStatus::Skipped, None);
        }
        self.ensure_inside(&path)?;
        self.mark(index, StepStatus::Moving, None)?;
        fs::create_dir(&path).map_err(|error| format!("新建文件夹「{}」失败：{error}", step.to))?;
        write_folder_record(self.connection, &self.repo_id, &self.root, &step.to)?;
        self.mark(index, StepStatus::Done, None)
    }

    /// 移动一个文件：记录、动磁盘、改库。上次已经移到了的只补库。
    fn relocate(&mut self, index: usize, direction: Direction) -> Result<(), String> {
        let step = self.steps[index].clone();
        let (from, to, started) = match direction {
            Direction::Forward => (&step.from, &step.to, StepStatus::Moving),
            Direction::Back => (&step.to, &step.from, StepStatus::Undoing),
        };
        // 退回一份做完的计划时，「完成」就是没开始退，不用猜上次断在哪。
        if step.status != StepStatus::Done {
            let here = whereabouts(self.connection, &self.root, &step, from, to)?;
            if here == Whereabouts::Arrived {
                return self.record(index, direction);
            }
        }
        let current = asset_path(self.connection, &step.asset_id)?;
        if current.as_deref() != Some(from) {
            return Err("文件之后又被移动或改名了，没有动它".to_string());
        }
        let (source, target) = (self.path(from), self.path(to));
        if !occupied(&source) {
            return Err(SOURCE_GONE.to_string());
        }
        if occupied(&target) {
            return Err(match direction {
                Direction::Forward => TARGET_TAKEN,
                Direction::Back => "原来的位置已有同名文件",
            }
            .to_string());
        }
        self.mark(index, started, None)?;
        #[cfg(test)]
        test_support::organize_crash_point("recorded");
        if direction == Direction::Back {
            // 原来的文件夹可能已经被删了。
            if let Some(parent) = target.parent().filter(|parent| !parent.exists()) {
                fs::create_dir_all(parent).map_err(io_error)?;
                write_folder_record(
                    self.connection,
                    &self.repo_id,
                    &self.root,
                    &parent_relative_path(to),
                )?;
            }
        }
        self.ensure_inside(&target)?;
        rename_without_replacing(&source, &target).map_err(|error| match error.kind() {
            std::io::ErrorKind::AlreadyExists => TARGET_TAKEN.to_string(),
            std::io::ErrorKind::NotFound => "文件或目标文件夹不见了".to_string(),
            _ => format!("移动失败：{error}"),
        })?;
        if self.reuses_places {
            flush_folders(&source, &target);
        }
        #[cfg(test)]
        test_support::organize_crash_point("moved");
        if let Err(error) = self.record(index, direction) {
            // 库里没记上就把文件放回去。放不回去也不要紧：这一步还停在「移动中」，下次按磁盘补记。
            if let Err(revert) = rename_without_replacing(&target, &source) {
                log_organize(
                    "error",
                    "revertFailed",
                    "文件移了但没有记进资源库，也没能放回原处，下次打开时会补记。",
                    &self.repo_id,
                    serde_json::json!({
                        "from": from, "to": to, "error": error, "revert": revert.to_string(),
                    }),
                );
                self.steps[index].error =
                    Some("文件移了，但没能记进资源库，下次打开时会补记".to_string());
                return Ok(());
            }
            return Err(format!("没能记进资源库，文件已放回原处：{error}"));
        }
        Ok(())
    }

    /// 计划存好以后，路上的文件夹可能被换成指到别处的链接。
    fn ensure_inside(&self, target: &Path) -> Result<(), String> {
        let folder = target.parent().ok_or("目标文件夹不见了")?;
        match folder.canonicalize() {
            Ok(folder) if folder.starts_with(&self.canonical_root) => Ok(()),
            Ok(_) => Err("目标文件夹指到资源库外面，不能往里移动".to_string()),
            Err(error) => Err(format!("目标文件夹不见了：{error}")),
        }
    }

    /// 在一个事务里改素材路径并记这一步的结果。
    fn record(&mut self, index: usize, direction: Direction) -> Result<(), String> {
        let step = self.steps[index].clone();
        let (from, to, status) = match direction {
            Direction::Forward => (&step.from, &step.to, StepStatus::Done),
            Direction::Back => (&step.to, &step.from, StepStatus::Undone),
        };
        let tx = self.connection.transaction().map_err(db_error)?;
        record_location(&tx, &self.repo_id, &self.root, &step.asset_id, from, to)?;
        set_step(&tx, &step, status, None).map_err(db_error)?;
        tx.commit().map_err(db_error)?;
        self.steps[index].status = status;
        self.steps[index].error = None;
        Ok(())
    }

    /// 记着完成、文件却还在原处：断电时记录落了盘，改名没落盘。素材路径已经是新的，把文件补移过去。
    /// 换位置时后面的步骤会让出终点、占上起点，所以要确认素材就该在终点，而且起点的正是这个文件。
    fn repeat_lost_move(&mut self, step: &Step) -> Result<(), String> {
        let (from, to) = (self.path(&step.from), self.path(&step.to));
        if occupied(&to)
            || !occupied(&from)
            || asset_path(self.connection, &step.asset_id)?.as_deref() != Some(&step.to)
            || !matches_record(self.connection, step, &from)?
        {
            return Ok(());
        }
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent).map_err(io_error)?;
        }
        self.ensure_inside(&to)?;
        rename_without_replacing(&from, &to).map_err(io_error)
    }

    /// 借了临时名字却没走到终点的文件，放回原处；原处也被占了就在旁边起个带序号的名字，不把临时名字留给用户。
    /// `returned` 是回到原处以后这一步算什么：前进时等于没移，退回时是退回了。
    fn rescue_parked(&mut self, returned: StepStatus) -> Result<(), String> {
        for index in 0..self.steps.len() {
            let step = self.steps[index].clone();
            if step.status != StepStatus::Done || !self.is_parked(&step) {
                continue;
            }
            let Some(place) = self.place_beside(&step)? else {
                continue;
            };
            let status = if place == step.from {
                returned
            } else {
                set_step_target(self.connection, &step, &place).map_err(db_error)?;
                self.steps[index].to = place.clone();
                StepStatus::Done
            };
            let error = (place != step.from)
                .then(|| format!("原来的位置和新位置都有别的文件，现在在「{place}」"));
            self.mark(index, status, error)?;
        }
        Ok(())
    }

    /// 把停在临时名字上的文件移到原处，或者原处旁边第一个空着的名字。
    fn place_beside(&mut self, step: &Step) -> Result<Option<String>, String> {
        let original = Path::new(&step.from);
        let stem = original
            .file_stem()
            .map(|stem| stem.to_string_lossy().to_string())
            .unwrap_or_default();
        let extension = original
            .extension()
            .map(|item| format!(".{}", item.to_string_lossy()))
            .unwrap_or_default();
        let folder = parent_relative_path(&step.from);
        let names =
            std::iter::once(step.from.clone()).chain((2..1000).map(|number| {
                join_relative_path(&folder, &format!("{stem} ({number}){extension}"))
            }));
        for place in names {
            match rename_without_replacing(&self.path(&step.to), &self.path(&place)) {
                Ok(()) => {
                    let tx = self.connection.transaction().map_err(db_error)?;
                    record_location(
                        &tx,
                        &self.repo_id,
                        &self.root,
                        &step.asset_id,
                        &step.to,
                        &place,
                    )?;
                    tx.commit().map_err(db_error)?;
                    return Ok(Some(place));
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(error) => {
                    log_organize(
                        "error",
                        "parkedFileStuck",
                        "借用临时名字的文件没能换回来。",
                        &self.repo_id,
                        serde_json::json!({ "path": step.to, "error": error.to_string() }),
                    );
                    return Ok(None);
                }
            }
        }
        Ok(None)
    }

    /// 删掉这次整理新建、现在空着的文件夹，从最里层删起。系统只肯删空的，里面有别的东西就留着。
    fn remove_empty_folders(&mut self) -> Result<(), String> {
        for index in (0..self.steps.len()).rev() {
            let step = self.steps[index].clone();
            if !step.is_folder() {
                continue;
            }
            match step.status {
                StepStatus::Done | StepStatus::Moving => {
                    match fs::remove_dir(self.path(&step.to)) {
                        Ok(()) => {}
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                        // 不是空的，留着。
                        Err(_) => continue,
                    }
                    self.connection
                        .execute(
                            "DELETE FROM directories WHERE repo_id = ?1 AND path = ?2",
                            params![self.repo_id, step.to],
                        )
                        .map_err(db_error)?;
                    self.mark(index, StepStatus::Undone, None)?;
                }
                StepStatus::Pending => self.mark(index, StepStatus::Skipped, None)?,
                _ => {}
            }
        }
        Ok(())
    }

    /// 记下计划的结局，按文件汇总结果：一个文件借过临时名字也只算一次。
    fn finish(
        self,
        status: OrganizePlanStatus,
        direction: Direction,
    ) -> Result<OrganizeResult, String> {
        // 有一步移了却没记上，计划就不能算完，留着下次补记。
        let unsettled = self.steps.iter().any(|step| {
            !step.is_folder() && matches!(step.status, StepStatus::Moving | StepStatus::Undoing)
        });
        let status = match direction {
            _ if !unsettled => status,
            Direction::Forward => OrganizePlanStatus::Running,
            Direction::Back => OrganizePlanStatus::Undoing,
        };
        set_plan_status(self.connection, &self.plan_id, status)?;
        let mut order = Vec::<&str>::new();
        let mut by_asset = HashMap::<&str, Vec<&Step>>::new();
        for step in self.steps.iter().filter(|step| !step.is_folder()) {
            let steps = by_asset.entry(&step.asset_id).or_default();
            if steps.is_empty() {
                order.push(&step.asset_id);
            }
            steps.push(step);
        }
        let mut moved = Vec::new();
        let mut failures = Vec::new();
        for asset_id in order {
            let steps = &by_asset[asset_id];
            match summarize(steps, direction) {
                Some(Ok(item)) => moved.push(item),
                Some(Err(failure)) => failures.push(failure),
                None => {}
            }
        }
        log_organize(
            "info",
            "planFinished",
            "整理计划执行完了。",
            &self.repo_id,
            serde_json::json!({
                "planId": self.plan_id, "status": status,
                "moved": moved.len(), "failed": failures.len(),
            }),
        );
        Ok(OrganizeResult {
            repo_id: self.repo_id,
            plan_id: self.plan_id,
            status,
            moved,
            failures,
        })
    }
}

/// 一个文件的几步合成一条结果。退回时，本来就没移过的不报。
fn summarize(
    steps: &[&Step],
    direction: Direction,
) -> Option<Result<FileRenamed, FileRenameFailure>> {
    let (first, last) = (steps.first()?, steps.last()?);
    let error = steps.iter().find_map(|step| step.error.clone());
    match direction {
        Direction::Forward => match error {
            Some(error) => Some(Err(FileRenameFailure {
                path: first.from.clone(),
                error,
            })),
            None => (last.status == StepStatus::Done).then(|| {
                Ok(FileRenamed {
                    path: first.from.clone(),
                    new_path: last.to.clone(),
                })
            }),
        },
        Direction::Back => {
            let stuck = steps
                .iter()
                .find(|step| matches!(step.status, StepStatus::Done | StepStatus::Undoing));
            if let Some(stuck) = stuck {
                return Some(Err(FileRenameFailure {
                    path: stuck.to.clone(),
                    error: error.unwrap_or_else(|| "没有退回".to_string()),
                }));
            }
            let returned = steps
                .iter()
                .rev()
                .find(|step| step.status == StepStatus::Undone)?;
            Some(Ok(FileRenamed {
                path: returned.to.clone(),
                new_path: first.from.clone(),
            }))
        }
    }
}

/// 一步记了「移动中」以后，文件到底在哪。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Whereabouts {
    /// 还没移，或者找不到了，由后面的步骤去报。
    Waiting,
    /// 已经在终点，只差记录。
    Arrived,
}

/// 按磁盘判断，名字的大小写也要对得上。
///
/// 算法：起点还有文件、终点没有，是没移。起点没有、终点有：记过「移动中」的就是移到了（动手前核对过终点是空的）；
/// 没记过的，终点那个文件的内容要对得上素材记录才算。两边都有：终点对得上而起点对不上才算移到了，
/// 其余当没移，之后会因为终点被占报冲突，两个文件都不动。
fn whereabouts(
    connection: &Connection,
    root: &Path,
    step: &Step,
    from: &str,
    to: &str,
) -> Result<Whereabouts, String> {
    let (source, target) = (root.join(from), root.join(to));
    let source_here = occupied_as_spelled(&source);
    if !occupied_as_spelled(&target) {
        return Ok(Whereabouts::Waiting);
    }
    let started = matches!(step.status, StepStatus::Moving | StepStatus::Undoing);
    if !source_here && started {
        return Ok(Whereabouts::Arrived);
    }
    let matches = |path: &Path| matches_record(connection, step, path);
    // 没开始移、起点也还在，就是没移，不用读文件内容。
    let arrived = if source_here {
        started && matches(&target)? && !matches(&source)?
    } else {
        matches(&target)?
    };
    Ok(if arrived {
        Whereabouts::Arrived
    } else {
        Whereabouts::Waiting
    })
}

/// 这个位置上的文件是不是这一步的素材，按库里记着的大小和哈希认。
fn matches_record(connection: &Connection, step: &Step, path: &Path) -> Result<bool, String> {
    let record = connection
        .query_row(
            "SELECT size_bytes, hash FROM assets WHERE asset_id = ?1",
            [&step.asset_id],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Option<String>>(1)?)),
        )
        .optional()
        .map_err(db_error)?;
    Ok(record.is_some_and(|(size, hash)| same_content(path, size, hash.as_deref())))
}

fn asset_path(connection: &Connection, asset_id: &str) -> Result<Option<String>, String> {
    connection
        .prepare_cached("SELECT path FROM assets WHERE asset_id = ?1")
        .and_then(|mut statement| statement.query_row([asset_id], |row| row.get(0)).optional())
        .map_err(db_error)
}

/// 文件已经在 `to` 了，把素材记录跟过去。标签、播放集、进度、历史和硬链接组都认素材编号，不用另外改。
fn record_location(
    tx: &Transaction<'_>,
    repo_id: &str,
    root: &Path,
    asset_id: &str,
    from: &str,
    to: &str,
) -> Result<(), String> {
    let absolute = root.join(to);
    let (_, modified_at) = file_stamp(&absolute)?;
    let name = to.rsplit('/').next().unwrap_or(to);
    let extension = Path::new(to)
        .extension()
        .map(|value| value.to_string_lossy().to_string())
        .unwrap_or_default();
    if asset_path(tx, asset_id)?.as_deref() == Some(from) {
        rename_file_asset_record(tx, repo_id, from, to, name, &extension, &modified_at)
            .map_err(db_error)?;
    }
    // 断电以后先跑过一次同步的，这个素材可能已经被记成删除。
    tx.execute(
        "UPDATE assets
         SET status = CASE status WHEN 'deleted' THEN 'synced' ELSE status END,
             local_absolute_path = CASE WHEN local_absolute_path IS NULL THEN NULL ELSE ?3 END
         WHERE asset_id = ?1 AND path = ?2",
        params![asset_id, to, absolute.to_string_lossy().to_string()],
    )
    .map_err(db_error)?;
    Ok(())
}

/// 新文件夹写进目录索引，文件夹树不用等下一次同步。
fn write_folder_record(
    connection: &mut Connection,
    repo_id: &str,
    root: &Path,
    folder: &str,
) -> Result<(), String> {
    let tx = connection.transaction().map_err(db_error)?;
    upsert_changed_directory_records(
        &tx,
        root,
        repo_id,
        &[],
        &std::collections::BTreeSet::from([folder.to_string()]),
        &std::collections::BTreeSet::new(),
    )
    .map_err(db_error)?;
    tx.commit().map_err(db_error)
}

fn with_asset_ids(
    connection: &Connection,
    repo_id: &str,
    moves: Vec<(String, String)>,
) -> Result<Vec<Relocation>, String> {
    let mut statement = connection
        .prepare("SELECT asset_id FROM assets WHERE repo_id = ?1 AND path = ?2")
        .map_err(db_error)?;
    moves
        .into_iter()
        .map(|(from, to)| {
            let asset_id = statement
                .query_row(params![repo_id, from], |row| row.get(0))
                .map_err(db_error)?;
            Ok(Relocation { asset_id, from, to })
        })
        .collect()
}

/// 计划编号里不会重复的那一段。
fn unique_suffix(repo_id: &str) -> String {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let count = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    sha256_hex(&[
        repo_id.as_bytes(),
        now_rfc3339().as_bytes(),
        &std::process::id().to_le_bytes(),
        &count.to_le_bytes(),
    ])
}

fn log_failures(repo_id: &str, failures: &[FileRenameFailure]) {
    if !failures.is_empty() {
        log_organize(
            "warn",
            "filesLeft",
            "整理时有文件没有动。",
            repo_id,
            serde_json::json!(failures),
        );
    }
}
