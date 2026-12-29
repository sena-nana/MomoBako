//! 把合并和标记交出去，以及结果回来以后的收尾。
//!
//! 同时只有一件：合并锁住别的文件变更，也等着批量编辑和撤销先做完；写进元数据的（合并、合成一组）还锁住正在看的
//! 素材，免得它带着旧版本号去存。处理好的组先从列表里拿掉，再照后端的重读一遍。

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use super::super::files::shared_name;
use super::super::player::yield_files;
use super::super::status::FailureSource;
use super::super::{ShellViewModel, operations};
use super::DuplicateEffect;
use super::drawn::Drawn;
use super::state::{KeptAll, Scattered, kept};
use super::words;
use crate::backend::services::repository::{
    CombineRequest, DuplicateKind, DuplicateMergeGroup, DuplicateMergeRequest,
    DuplicateMergeResponse, KeepAllRequest, OperationAction,
};

/// 有别的改动没做完。
pub(super) fn blocked(model: &ShellViewModel) -> bool {
    model.duplicates.working
        || model.files.mutating
        || model.files.batch_busy()
        || !model.operations.idle()
}

/// 现在能不能交出一件；不能时写进状态区。
fn ready(model: &mut ShellViewModel) -> Option<String> {
    if blocked(model) {
        eprintln!("Nana 现在不能处理重复的：别的改动还没做完");
        let message = "别的改动还没做完，稍后再试";
        model.status.warn(FailureSource::Duplicates, message);
        return None;
    }
    model.duplicates.kept = None;
    model.workspace.active_repo_id.clone()
}

/// 来源自己管文件的库不能并。界面上没有按钮，这里再挡一次。
fn managed(source: Option<&String>) -> bool {
    if let Some(name) = source {
        eprintln!("Nana 这个库的文件由 {name} 管，不能在这里并");
    }
    source.is_some()
}

/// 并一样的：`only` 是哪一组，没有时除了会拆散成套东西的全部。
pub(super) fn merge_same(model: &mut ShellViewModel, only: Option<&str>) {
    let Some(repo_id) = ready(model) else {
        return;
    };
    let Some(list) = model.duplicates.same.list.clone() else {
        return;
    };
    if managed(list.files.managed_by.as_ref()) {
        return;
    }
    if only.is_none() && (list.files.reading || list.files.unseen.is_some()) {
        eprintln!("Nana 还没看全有没有别的文件用着重复的，不全部并好");
        return;
    }
    let chosen = model.duplicates.chosen.clone();
    let mut paths = Vec::new();
    let mut groups = Vec::new();
    let mut keys = HashSet::new();
    let picked = list.files.groups.iter();
    let picked = picked.filter(|group| match only {
        Some(only) => only == group.key,
        None => group.torn_from(kept(&chosen, group)).is_none(),
    });
    for group in picked {
        let keep = kept(&chosen, group).to_string();
        let copies = group.copies.iter().map(|copy| &copy.picture);
        let dropped = copies.filter(|copy| copy.asset_id != keep);
        let mut drop = Vec::new();
        for copy in dropped {
            drop.push(copy.asset_id.clone());
            paths.push(copy.path.clone());
        }
        keys.insert(group.key.clone());
        groups.push(DuplicateMergeGroup {
            keep,
            drop,
            seen: None,
        });
    }
    if groups.is_empty() {
        eprintln!("Nana 要并的那一组已经不在列表里：{only:?}");
        return;
    }
    if hand_over(model, request_of(repo_id, groups), paths) {
        let failures = &mut model.duplicates.failures;
        if failures.keys().any(|key| keys.contains(key)) {
            Arc::make_mut(failures).retain(|key, _| !keys.contains(key));
        }
    }
}

/// 画出来的几张里留这一张，别的并过去。没画出来的不动。
pub(super) fn keep_picture(model: &mut ShellViewModel, drawn: &Drawn, asset_id: &str) {
    let Some(repo_id) = ready(model) else {
        return;
    };
    let list = model.duplicates.near.list.as_ref();
    if managed(list.and_then(|list| list.pictures.managed_by.as_ref())) {
        return;
    }
    let pictures = drawn.pictures();
    if !pictures.iter().any(|picture| picture.asset_id == asset_id) {
        eprintln!("Nana 要留的那一张不在画出来的几张里：{asset_id}");
        return;
    }
    let others = || {
        let others = pictures.iter();
        others.filter(|picture| picture.asset_id != asset_id)
    };
    let paths = others().map(|picture| picture.path.clone()).collect();
    let groups = vec![DuplicateMergeGroup {
        keep: asset_id.to_string(),
        drop: others().map(|picture| picture.asset_id.clone()).collect(),
        seen: Some(drawn.seen()),
    }];
    hand_over(model, request_of(repo_id, groups), paths);
}

/// 要并的几组。成批的后端会再看一遍有没有别的文件用着它们。
fn request_of(repo_id: String, groups: Vec<DuplicateMergeGroup>) -> DuplicateMergeRequest {
    DuplicateMergeRequest {
        repo_id,
        groups,
        even_if_needed: false,
    }
}

/// 锁住要动的素材和文件，交出去。`paths` 是要进回收站的。返回有没有交出去。
fn hand_over(
    model: &mut ShellViewModel,
    request: DuplicateMergeRequest,
    paths: Vec<String>,
) -> bool {
    let assets = request.groups.iter();
    let assets = assets.flat_map(|group| group.drop.iter().chain([&group.keep]));
    let assets = assets.cloned().collect::<BTreeSet<_>>();
    if !hold(model, &request.repo_id, assets) {
        return false;
    }
    model.duplicates.working = true;
    model.files.merge_duplicates(request, paths);
    true
}

/// 锁住这些素材的编辑。正在看的还没存好时不开始，写进状态区。
fn hold(model: &mut ShellViewModel, repo_id: &str, assets: BTreeSet<String>) -> bool {
    match model.inspect.begin_batch_write(repo_id, assets) {
        Ok(()) => true,
        Err(error) => {
            eprintln!("Nana 现在不能处理重复的：{error}");
            model.status.warn(FailureSource::Duplicates, error);
            false
        }
    }
}

/// 放开编辑；正在看的那一个写过时读回新的版本号。
fn release(model: &mut ShellViewModel, repo_id: &str, touched: impl Fn(&str) -> bool) {
    let current = model.inspect.current_asset_id().map(str::to_string);
    let current = current.filter(|current| touched(current));
    model.inspect.end_batch_write(repo_id, current.as_deref());
    if let Some(asset_id) = current {
        let repo_id = repo_id.to_string();
        model.inspect.queue_refresh_asset(repo_id, asset_id);
    }
}

/// 合并有结果了。出错（多半是取消）时也可能已经动了一部分，照样重读。
pub(super) fn merged(
    model: &mut ShellViewModel,
    request: DuplicateMergeRequest,
    result: Result<DuplicateMergeResponse, String>,
) {
    let repo_id = &request.repo_id;
    yield_files::settled(model, repo_id, result.is_ok(), None);
    model.files.end_left_running(repo_id);
    if model.workspace.active_repo_id.as_deref() != Some(repo_id.as_str()) {
        eprintln!("Nana 合并的结果回来时已经换了资源库：{repo_id}");
        model.inspect.end_batch_write(repo_id, None);
        return;
    }
    model.duplicates.working = false;
    model.files.finish_operation(result.is_ok(), &[]);
    release(model, repo_id, |current| {
        let mut groups = request.groups.iter();
        groups.any(|group| group.keep == current || group.drop.iter().any(|id| id == current))
    });
    match result {
        Ok(response) => report(model, &request, &response),
        // 取消不是出错，停在哪算哪。
        Err(error) if error.contains("cancelled") => eprintln!("Nana 合并已取消：{error}"),
        Err(error) => {
            let message = format!("没有并成：{error}");
            model.status.fail(FailureSource::Duplicates, message);
        }
    }
    operations::reread(model, repo_id, true);
    // 播放集里的条目、合集跟着换到留下的那一份。
    model.sidebar.reload_playlists(None);
    model.reload_duplicates();
}

/// 并好的先拿掉，没并成的说清楚。
fn report(
    model: &mut ShellViewModel,
    request: &DuplicateMergeRequest,
    response: &DuplicateMergeResponse,
) {
    let errors = response.failures.iter();
    let errors = errors
        .map(|failure| (failure.keep.as_str(), failure.error.as_str()))
        .collect::<HashMap<_, _>>();
    for (keep, error) in &errors {
        eprintln!("Nana 有一组没有并成，要留的是 {keep}：{error}");
    }
    if request.groups.iter().any(|group| group.seen.is_some()) {
        if let Some(error) = errors.values().next() {
            let message = format!("没有并成：{error}");
            model.status.fail(FailureSource::Duplicates, message);
        } else if !response.cancelled {
            for group in &request.groups {
                let gone = group.drop.iter().collect::<HashSet<_>>();
                let seen = group.drop.iter().chain([&group.keep]).collect();
                model.duplicates.drop_near(&seen, &gone);
            }
        }
        return;
    }
    let Some(list) = model.duplicates.same.list.clone() else {
        return;
    };
    let kept = request.groups.iter().map(|group| group.keep.as_str());
    let kept = kept.collect::<HashSet<_>>();
    let mut done = HashSet::new();
    let mut failed = HashMap::new();
    for group in &list.files.groups {
        let mut copies = group.copies.iter().map(|copy| &copy.picture.asset_id);
        let Some(keep) = copies.find(|id| kept.contains(id.as_str())) else {
            continue;
        };
        match errors.get(keep.as_str()) {
            Some(error) => {
                failed.insert(group.key.clone(), error.to_string());
            }
            // 中途停下时不知道停在哪一组，等重读。
            None if !response.cancelled => {
                done.insert(group.key.clone());
            }
            None => {}
        }
    }
    if request.groups.len() > 1 && !failed.is_empty() {
        let message = words::left(failed.len());
        model.status.warn(FailureSource::Duplicates, message);
    }
    model.duplicates.drop_same(&done);
    if !failed.is_empty() {
        model.duplicates.note_failures(failed);
    }
}

/// 没并成的组重读以后散了，写在组里的原因看不到了，改在状态区说。
pub(super) fn tell_scattered(model: &mut ShellViewModel, scattered: Scattered) {
    let Some(error) = scattered.errors.first() else {
        return;
    };
    if scattered.untold {
        let message = words::scattered(scattered.errors.len(), error, scattered.left);
        model.status.warn(FailureSource::Duplicates, message);
    } else if scattered.left == 0 {
        // 早就说过的，后来那几组也没了，不再指着它们说。
        model.status.resolve(FailureSource::Duplicates);
    }
}

/// 一样的这一组都留着，以后不再列。
pub(super) fn keep_same(model: &mut ShellViewModel, key: &str) {
    let Some(repo_id) = ready(model) else {
        return;
    };
    let list = model.duplicates.same.list.as_ref();
    let Some(group) = list.and_then(|list| list.group(key)) else {
        eprintln!("Nana 要都留着的那一组已经不在列表里：{key}");
        return;
    };
    let copies = group.copies.iter().map(|copy| &copy.picture);
    let seen = copies.map(|copy| (copy.asset_id.clone(), copy.content_key.clone()));
    let request = KeepAllRequest {
        repo_id,
        kind: DuplicateKind::Same,
        seen: seen.collect(),
    };
    model.duplicates.working = true;
    model
        .duplicates
        .effects
        .push(DuplicateEffect::Keep(request));
}

/// 画出来的这几张不是一回事，以后不再列在一起。
pub(super) fn apart(model: &mut ShellViewModel, drawn: &Drawn) {
    let Some(repo_id) = ready(model) else {
        return;
    };
    let request = KeepAllRequest {
        repo_id,
        kind: DuplicateKind::Similar,
        seen: drawn.seen(),
    };
    model.duplicates.working = true;
    model
        .duplicates
        .effects
        .push(DuplicateEffect::Keep(request));
}

/// 撤掉刚才的「都留着」「不是一回事」，和「最近做过的事」里撤它一样。只动记录，不用让出文件。
pub(super) fn undo_kept(model: &mut ShellViewModel) {
    let Some(kept) = model.duplicates.kept.clone() else {
        eprintln!("Nana 没有刚记下的都留着可撤");
        return;
    };
    let undo = OperationAction::Undo;
    let started = operations::start(model, undo, kept.operation_id, false, BTreeSet::new());
    if let Err(error) = started {
        eprintln!("Nana 现在不能撤销都留着：{error}");
        model.status.warn(FailureSource::Duplicates, error);
    }
}

/// 「都留着」「不是一回事」记好了。
pub(super) fn kept_all(
    model: &mut ShellViewModel,
    request: KeepAllRequest,
    result: Result<Option<String>, String>,
) {
    if !settled_here(model, &request.repo_id) {
        return;
    }
    let operation_id = match result {
        Ok(operation_id) => operation_id,
        Err(error) => {
            eprintln!("Nana 没能记下都留着：{error}");
            let message = format!("没能记下来：{error}");
            model.status.fail(FailureSource::Duplicates, message);
            model.reload_duplicates();
            return;
        }
    };
    // 早就定过的没有记录，也就没有可撤的。
    model.duplicates.kept = operation_id.map(|operation_id| KeptAll {
        words: words::kept_all(request.kind, request.seen.len()),
        operation_id,
    });
    let ids = request.seen.keys().collect::<HashSet<_>>();
    match request.kind {
        DuplicateKind::Same => {
            let groups = model.duplicates.same.list.iter();
            let groups = groups.flat_map(|list| &list.files.groups);
            let gone = groups
                .filter(|group| {
                    let mut copies = group.copies.iter();
                    copies.all(|copy| ids.contains(&copy.picture.asset_id))
                })
                .map(|group| group.key.clone())
                .collect();
            model.duplicates.drop_same(&gone);
        }
        DuplicateKind::Similar => model.duplicates.drop_near(&ids, &HashSet::new()),
    }
    model.reload_duplicates();
}

/// 记录写完了：还在这个资源库里就解锁。
fn settled_here(model: &mut ShellViewModel, repo_id: &str) -> bool {
    if model.workspace.active_repo_id.as_deref() != Some(repo_id) {
        eprintln!("Nana 处理重复的结果回来时已经换了资源库：{repo_id}");
        return false;
    }
    model.duplicates.working = false;
    true
}

/// 画出来的这几张合成一组，和多选「合成一组」写的是同一种组。
pub(super) fn combine(model: &mut ShellViewModel, drawn: &Drawn) {
    let Some(repo_id) = ready(model) else {
        return;
    };
    let names = drawn.pictures().iter();
    let names = names
        .map(|picture| words::stem(&picture.filename))
        .collect::<Vec<_>>();
    let request = CombineRequest {
        repo_id,
        title: shared_name(&names),
        seen: drawn.seen(),
    };
    let assets = request.seen.keys().cloned().collect();
    if !hold(model, &request.repo_id, assets) {
        return;
    }
    model.duplicates.working = true;
    model
        .duplicates
        .effects
        .push(DuplicateEffect::Combine(request));
}

/// 合成一组写完了。有几件没写成时说清楚，列表照后端的来。
pub(super) fn combined(
    model: &mut ShellViewModel,
    request: &CombineRequest,
    result: Result<Vec<String>, String>,
) {
    let repo_id = &request.repo_id;
    if !settled_here(model, repo_id) {
        model.inspect.end_batch_write(repo_id, None);
        return;
    }
    release(model, repo_id, |current| request.seen.contains_key(current));
    let trouble = match &result {
        Ok(failures) => failures.first(),
        Err(error) => Some(error),
    };
    match trouble {
        None => {
            let seen = request.seen.keys().collect();
            model.duplicates.drop_near(&seen, &HashSet::new());
        }
        Some(error) => {
            eprintln!("Nana 没能合成一组：{error}");
            let message = format!("没能合成一组：{error}");
            model.status.fail(FailureSource::Duplicates, message);
        }
    }
    if result.is_ok() {
        operations::reread(model, repo_id, false);
    }
    model.reload_duplicates();
}
