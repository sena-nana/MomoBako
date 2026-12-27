//! 按模板整理：核对用户确认过的结果，登记成一件操作去做；停在半路的计划继续或退回。
//!
//! 怎么一步步移动、断电后怎么接着做，都在 `operation`。计划就是一件 `organize` 操作，模板放在 `detail` 里。

use super::template::Template;
use super::*;
use crate::services::repository::operation::{
    carry_on, find_headers, folded, is_temporary, journeys, load_items, progress, Direction, Item,
    ItemState, What,
};

/// 报进度的回调。
type Emit<'a> = &'a mut dyn FnMut(OperationProgress) -> Result<(), String>;

/// 用户确认以后执行：重新核对，登记好，逐步移动。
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
    let (repo, connection) = open_organizable(state, &request.repo_id)?;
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
    let mut operation = Operation::begin(
        state,
        &request.repo_id,
        state.desktop_origin(),
        OperationKind::Organize,
        |count| format!("按模板整理 {count} 项"),
    )?
    .with_detail(&request.template);
    let plan_id = operation.id().to_string();
    let steps = operation.arrange_moves(&moves)?;
    if !steps.is_empty() {
        log_organize(
            "info",
            "planReady",
            "整理计划排好了，开始移动。",
            &request.repo_id,
            serde_json::json!({ "planId": plan_id, "steps": steps.len() }),
        );
    }
    let done = operation.perform(steps, cancellation, &mut |done, total| {
        emit(progress("organize", "正在移动文件", done, total))
    });
    let steps = match done {
        Ok(steps) => steps.to_vec(),
        Err(error) => {
            // 停在半路的留着，由用户决定继续还是退回。
            operation.leave_unfinished();
            return Err(error);
        }
    };
    let status = match operation.finish(None)? {
        Some(_) => OrganizePlanStatus::Done,
        None => OrganizePlanStatus::Undone,
    };
    let mut result = collect(request.repo_id, plan_id, status, &steps, Direction::Forward);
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
    open_organizable(state, &request.repo_id)?;
    let label = match request.action {
        OrganizePlanAction::Continue => "正在移动文件",
        OrganizePlanAction::Undo => "正在退回文件",
    };
    let (header, steps, direction) = carry_on(
        state,
        &request.repo_id,
        &request.plan_id,
        |header| match (header.state, request.action) {
            (OperationState::Undone, _) => Err("这次整理已经退回了".to_string()),
            (OperationState::Done, OrganizePlanAction::Continue) => {
                Err("这次整理已经做完了".to_string())
            }
            (OperationState::Undoing, _) | (_, OrganizePlanAction::Undo) => Ok(true),
            (OperationState::Running, OrganizePlanAction::Continue) => Ok(false),
        },
        cancellation,
        &mut |done, total| emit(progress("organize", label, done, total)),
    )?;
    let result = collect(
        request.repo_id.clone(),
        header.operation_id,
        plan_status(header.state),
        &steps,
        direction,
    );
    log_failures(&result.repo_id, &result.failures);
    Ok(result)
}

fn plan_status(state: OperationState) -> OrganizePlanStatus {
    match state {
        OperationState::Running => OrganizePlanStatus::Running,
        OperationState::Done => OrganizePlanStatus::Done,
        OperationState::Undoing => OrganizePlanStatus::Undoing,
        OperationState::Undone => OrganizePlanStatus::Undone,
    }
}

/// 逐个文件报告结果。退回时，本来就没移过的不报。
fn collect(
    repo_id: String,
    plan_id: String,
    status: OrganizePlanStatus,
    steps: &[Item],
    direction: Direction,
) -> OrganizeResult {
    let mut result = OrganizeResult {
        repo_id,
        plan_id,
        status,
        moved: Vec::new(),
        failures: Vec::new(),
    };
    for journey in journeys(steps) {
        let left = match direction {
            Direction::Forward => journey
                .error()
                .map(|error| (journey.from.to_string(), error)),
            Direction::Back => journey.stuck().map(|step| {
                let at = step.paths().map_or("", |(_, to)| to);
                let error = journey.error();
                (
                    at.to_string(),
                    error.unwrap_or_else(|| "没有退回".to_string()),
                )
            }),
        };
        match left {
            Some((path, error)) => result.failures.push(FileRenameFailure { path, error }),
            None => result.moved.extend(journey.moved(direction)),
        }
    }
    result
}

/// 这个资源库的整理计划，新的在前。没做完的和做完还能退回的都在里面。
pub(in super::super) fn list_organize_plans(
    state: &RepositoryState,
    repo_id: &str,
) -> Result<Vec<OrganizePlanSummary>, String> {
    let (repo, connection) = revision::open_repository(state, repo_id)?;
    find_headers(
        &connection,
        "repo_id = ?1 AND kind = 'organize' ORDER BY sequence DESC",
        &[&repo.library],
    )
    .map_err(db_error)?
    .into_iter()
    .map(|header| {
        let steps = load_items(&connection, &header.operation_id)?;
        let assets = |keep: &dyn Fn(&Item) -> bool| {
            steps
                .iter()
                .filter(|step| step.what == What::File && keep(step))
                .map(|step| step.target.as_str())
                .collect::<HashSet<_>>()
                .len()
        };
        let arrived = |step: &Item| {
            step.state == ItemState::Done && step.paths().is_some_and(|(_, to)| !is_temporary(to))
        };
        Ok(OrganizePlanSummary {
            repo_id: repo_id.to_string(),
            status: plan_status(header.state),
            total: assets(&|_| true),
            moved: assets(&arrived),
            plan_id: header.operation_id,
            template: header.detail.unwrap_or_default(),
            created_at: header.created_at,
            updated_at: header.updated_at,
        })
    })
    .collect()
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
