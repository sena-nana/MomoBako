//! 整理计划和步骤的存取。
//!
//! `organize_steps` 里 `asset_id` 和 `from_path` 都空着的一行是「新建文件夹」，其余每行是一次移动。

use super::disk::folded;
use super::plan::{is_temporary, PlannedStep};
use super::*;

/// 每个资源库最多留多少份已经结束的计划，再多就从最旧的删起；没做完的一直留着。
const KEPT_FINISHED_PLANS: usize = 20;

/// 一步走到哪了。动手之前先记「移动中」「退回中」，动完再记结果，所以停在这两种状态的步骤要看磁盘才知道做没做成。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StepStatus {
    Pending,
    Moving,
    Done,
    /// 没移成，文件还在原处。
    Failed,
    Undoing,
    /// 移过，又退回了。
    Undone,
    /// 还没移就整批退回，不用移了。
    Skipped,
}

impl StepStatus {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Moving => "moving",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Undoing => "undoing",
            Self::Undone => "undone",
            Self::Skipped => "skipped",
        }
    }

    fn parse(value: &str) -> Result<Self, String> {
        [
            Self::Pending,
            Self::Moving,
            Self::Done,
            Self::Failed,
            Self::Undoing,
            Self::Undone,
            Self::Skipped,
        ]
        .into_iter()
        .find(|status| status.as_str() == value)
        .ok_or_else(|| format!("整理步骤的状态认不出：{value}"))
    }
}

/// 存着的一步。
#[derive(Debug, Clone)]
pub(super) struct Step {
    pub plan_id: String,
    pub index: i64,
    pub asset_id: String,
    pub from: String,
    pub to: String,
    pub status: StepStatus,
    pub error: Option<String>,
}

impl Step {
    pub(super) fn is_folder(&self) -> bool {
        self.asset_id.is_empty()
    }
}

fn plan_status_text(status: OrganizePlanStatus) -> &'static str {
    match status {
        OrganizePlanStatus::Running => "running",
        OrganizePlanStatus::Done => "done",
        OrganizePlanStatus::Undoing => "undoing",
        OrganizePlanStatus::Undone => "undone",
    }
}

fn parse_plan_status(value: &str) -> Result<OrganizePlanStatus, String> {
    match value {
        "running" => Ok(OrganizePlanStatus::Running),
        "done" => Ok(OrganizePlanStatus::Done),
        "undoing" => Ok(OrganizePlanStatus::Undoing),
        "undone" => Ok(OrganizePlanStatus::Undone),
        _ => Err(format!("整理计划的状态认不出：{value}")),
    }
}

/// 有文件要去的位置正好是另一个文件的起点（互换、接龙）。
///
/// 这种计划断电以后光看磁盘分不清：起点上还有文件，可能是没移，也可能是别的文件已经接了过来。
pub(super) fn reuses_places(steps: &[Step]) -> bool {
    let starts = steps
        .iter()
        .filter(|step| !step.is_folder())
        .map(|step| folded(&step.from))
        .collect::<HashSet<_>>();
    steps
        .iter()
        .any(|step| !step.is_folder() && starts.contains(&folded(&step.to)))
}

/// 之后的每次写入都等磁盘确认。连接用完就关，不用改回来。
pub(super) fn wait_for_disk(connection: &Connection) -> Result<(), String> {
    connection
        .pragma_update(None, "synchronous", "FULL")
        .map_err(db_error)
}

/// 开始移动之前把整份计划存好。计划要落到盘上才算数，所以这一次写入等磁盘确认；之后每步的状态写入平时不等，
/// 断电丢掉的那几条靠磁盘上的实际情况补。位置互相占用的计划补不出来，每一步都等（[`reuses_places`]）。
pub(super) fn save_plan(
    connection: &mut Connection,
    repo_id: &str,
    plan_id: &str,
    template: &str,
    steps: &[PlannedStep],
) -> Result<(), String> {
    connection
        .pragma_update(None, "synchronous", "FULL")
        .map_err(db_error)?;
    let saved = insert_plan(connection, repo_id, plan_id, template, steps).map_err(db_error);
    connection
        .pragma_update(None, "synchronous", "NORMAL")
        .map_err(db_error)?;
    saved
}

fn insert_plan(
    connection: &mut Connection,
    repo_id: &str,
    plan_id: &str,
    template: &str,
    steps: &[PlannedStep],
) -> Result<(), rusqlite::Error> {
    let tx = connection.transaction()?;
    let now = now_rfc3339();
    tx.execute(
        "INSERT INTO organize_plans (plan_id, repo_id, template, status, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
        params![
            plan_id,
            repo_id,
            template,
            plan_status_text(OrganizePlanStatus::Running),
            now
        ],
    )?;
    {
        let mut insert = tx.prepare(
            "INSERT INTO organize_steps (plan_id, step_index, asset_id, from_path, to_path, status)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )?;
        for (index, step) in steps.iter().enumerate() {
            insert.execute(params![
                plan_id,
                index as i64,
                step.asset_id,
                step.from,
                step.to,
                StepStatus::Pending.as_str()
            ])?;
        }
    }
    tx.execute(
        "DELETE FROM organize_plans
         WHERE repo_id = ?1 AND status IN ('done', 'undone') AND plan_id NOT IN (
           SELECT plan_id FROM organize_plans
           WHERE repo_id = ?1 AND status IN ('done', 'undone')
           ORDER BY updated_at DESC LIMIT ?2
         )",
        params![repo_id, KEPT_FINISHED_PLANS as i64],
    )?;
    tx.commit()
}

/// 计划现在的状态。
pub(super) fn load_plan_status(
    connection: &Connection,
    repo_id: &str,
    plan_id: &str,
) -> Result<OrganizePlanStatus, String> {
    let status = connection
        .query_row(
            "SELECT status FROM organize_plans WHERE repo_id = ?1 AND plan_id = ?2",
            params![repo_id, plan_id],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(db_error)?
        .ok_or("这份整理计划已经不在了")?;
    parse_plan_status(&status)
}

pub(super) fn set_plan_status(
    connection: &Connection,
    plan_id: &str,
    status: OrganizePlanStatus,
) -> Result<(), String> {
    connection
        .execute(
            "UPDATE organize_plans SET status = ?2, updated_at = ?3 WHERE plan_id = ?1",
            params![plan_id, plan_status_text(status), now_rfc3339()],
        )
        .map(|_| ())
        .map_err(db_error)
}

fn read_steps(connection: &Connection, condition: &str, value: &str) -> Result<Vec<Step>, String> {
    let mut statement = connection
        .prepare(&format!(
            "SELECT step.plan_id, step.step_index, step.asset_id, step.from_path, step.to_path,
                    step.status, step.error
             FROM organize_steps step JOIN organize_plans plan ON plan.plan_id = step.plan_id
             WHERE {condition} ORDER BY plan.created_at, step.step_index"
        ))
        .map_err(db_error)?;
    let rows = statement
        .query_map([value], |row| {
            Ok((
                Step {
                    plan_id: row.get(0)?,
                    index: row.get(1)?,
                    asset_id: row.get(2)?,
                    from: row.get(3)?,
                    to: row.get(4)?,
                    status: StepStatus::Pending,
                    error: row.get(6)?,
                },
                row.get::<_, String>(5)?,
            ))
        })
        .map_err(db_error)?;
    rows.map(|row| {
        let (step, status) = row.map_err(db_error)?;
        Ok(Step {
            status: StepStatus::parse(&status)?,
            ..step
        })
    })
    .collect()
}

pub(super) fn load_steps(connection: &Connection, plan_id: &str) -> Result<Vec<Step>, String> {
    read_steps(connection, "step.plan_id = ?1", plan_id)
}

/// 没做完的计划里，还没有定论的移动。绝大多数时候一条也没有。
pub(super) fn load_unsettled_moves(
    connection: &Connection,
    repo_id: &str,
) -> Result<Vec<Step>, String> {
    read_steps(
        connection,
        "plan.repo_id = ?1 AND plan.status IN ('running', 'undoing') AND step.asset_id != ''
         AND step.status IN ('pending', 'moving', 'undoing')",
        repo_id,
    )
}

pub(super) fn set_step(
    connection: &Connection,
    step: &Step,
    status: StepStatus,
    error: Option<&str>,
) -> Result<(), rusqlite::Error> {
    connection
        .prepare_cached(
            "UPDATE organize_steps SET status = ?3, error = ?4
             WHERE plan_id = ?1 AND step_index = ?2",
        )?
        .execute(params![step.plan_id, step.index, status.as_str(), error])
        .map(|_| ())
}

/// 借临时名字的那一步最后停在了别处，把终点改成实际的位置，以后退回才找得到。
pub(super) fn set_step_target(
    connection: &Connection,
    step: &Step,
    target: &str,
) -> Result<(), rusqlite::Error> {
    connection
        .execute(
            "UPDATE organize_steps SET to_path = ?3 WHERE plan_id = ?1 AND step_index = ?2",
            params![step.plan_id, step.index, target],
        )
        .map(|_| ())
}

/// 这个资源库的整理计划，新的在前。没做完的和做完还能退回的都在里面。
pub(in super::super) fn list_organize_plans(
    state: &RepositoryState,
    repo_id: &str,
) -> Result<Vec<OrganizePlanSummary>, String> {
    let (_, connection) = revision::open_repository(state, repo_id)?;
    let mut statement = connection
        .prepare(
            "SELECT plan_id, template, status, created_at, updated_at FROM organize_plans
             WHERE repo_id = ?1 ORDER BY created_at DESC, plan_id",
        )
        .map_err(db_error)?;
    let plans = statement
        .query_map([repo_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
            ))
        })
        .map_err(db_error)?
        .collect::<Result<Vec<_>, _>>()
        .map_err(db_error)?;
    plans
        .into_iter()
        .map(|(plan_id, template, status, created_at, updated_at)| {
            let steps = load_steps(&connection, &plan_id)?;
            let assets = |keep: &dyn Fn(&Step) -> bool| {
                steps
                    .iter()
                    .filter(|step| !step.is_folder() && keep(step))
                    .map(|step| step.asset_id.as_str())
                    .collect::<HashSet<_>>()
                    .len()
            };
            Ok(OrganizePlanSummary {
                repo_id: repo_id.to_string(),
                status: parse_plan_status(&status)?,
                total: assets(&|_| true),
                moved: assets(&|step| step.status == StepStatus::Done && !is_temporary(&step.to)),
                plan_id,
                template,
                created_at,
                updated_at,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(asset_id: &str, from: &str, to: &str) -> Step {
        Step {
            plan_id: "p".into(),
            index: 0,
            asset_id: asset_id.into(),
            from: from.into(),
            to: to.into(),
            status: StepStatus::Pending,
            error: None,
        }
    }

    /// 互换和接龙的计划认得出来；普通移动和新建文件夹不算，不必每步都等磁盘。
    #[test]
    fn plans_that_reuse_places_wait_for_the_disk() {
        let plain = [step("", "", "音乐"), step("a", "a.txt", "音乐/a.txt")];
        assert!(!reuses_places(&plain));
        let chain = [step("b", "B.txt", "c.txt"), step("a", "a.txt", "b.txt")];
        assert!(reuses_places(&chain));

        let connection = Connection::open_in_memory().expect("库");
        wait_for_disk(&connection).expect("设置");
        let level = connection
            .pragma_query_value(None, "synchronous", |row| row.get::<_, i64>(0))
            .expect("读回");
        assert_eq!(level, 2);
    }
}
