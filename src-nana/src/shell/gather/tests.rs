use super::*;
use crate::backend::services::repository::{GatherDuplicate, GatherFailure, GatheredEntry};
use crate::shell::workspace::StartupStatus;

const REPO: &str = "repo";

/// 看着「夏日企划」的壳层。
fn model() -> ShellViewModel {
    let mut model = ShellViewModel::default();
    model.workspace.startup.status = StartupStatus::Ready;
    model.workspace.active_repo_id = Some(REPO.into());
    model.repository_id = Some(REPO.into());
    model.files.current_path = "夏日企划".into();
    model
}

fn request(items: usize) -> GatherRequest {
    let paths = (0..items).map(|index| format!("D:\\图\\{index}.png"));
    GatherRequest {
        repo_id: REPO.into(),
        parent_path: Some("夏日企划".into()),
        method: GatherMethod::Paste,
        on_duplicate: DuplicateChoice::default(),
        items: path_items(paths),
    }
}

fn response(collected: &[&str], known: &[&str]) -> GatherResponse {
    let count = collected.len();
    GatherResponse {
        repo_id: REPO.into(),
        parent_path: "夏日企划".into(),
        collected: collected
            .iter()
            .enumerate()
            .map(|(index, path)| GatheredEntry {
                index,
                path: path.to_string(),
                asset_id: Some(format!("asset-{index}")),
                is_folder: false,
            })
            .collect(),
        duplicates: known
            .iter()
            .enumerate()
            .map(|(index, path)| GatherDuplicate {
                index: count + index,
                name: "新的.png".into(),
                path: path.to_string(),
                asset_id: Some(format!("known-{index}")),
                thumbnail_path: None,
                is_folder: false,
                merged: true,
                unmerged: false,
                replaced: false,
            })
            .collect(),
        failed: Vec::new(),
        operation_id: (!collected.is_empty()).then(|| "op-1".into()),
    }
}

fn settle(model: &mut ShellViewModel, request: GatherRequest, response: GatherResponse) {
    reduce(
        model,
        GatherMessage::Settled {
            request,
            result: Ok(response),
        },
    );
}

#[test]
fn what_came_in_is_told_only_in_its_folder() {
    let mut model = model();
    let came = ["夏日企划/a.png", "夏日企划/b.png", "夏日企划/c.png"];
    settle(&mut model, request(4), response(&came, &["海报/旧.png"]));
    let outcome = model.gather.outcome_in("夏日企划").expect("outcome");
    assert_eq!(
        outcome.sentence(),
        "刚从剪贴板收进来 3 项，还有 1 项库里有了。"
    );
    assert_eq!(outcome.known_title(), "这张库里有了");
    assert_eq!(outcome.known_note(), "在「海报」，标签和来历并过去了");
    let mut folder = outcome.clone();
    (folder.known[0].merged, folder.known[0].unmerged) = (false, true);
    assert_eq!(
        folder.known_note(),
        "在「海报」。文件夹记不了标签和来历，它的没有并过去"
    );
    assert!(model.gather.outcome_in("海报").is_none());
    assert!(model.gather.is_fresh("夏日企划/b.png"));
    assert!(!model.gather.is_fresh("海报/旧.png"));
}

#[test]
fn a_change_of_mind_asks_once_for_all_of_them() {
    let mut model = model();
    settle(
        &mut model,
        request(3),
        response(&["夏日企划/a.png"], &["海报/旧.png", "旧.png"]),
    );
    reduce(&mut model, GatherMessage::Again(DuplicateChoice::KeepBoth));
    let [GatherEffect::Run(again)] = model.gather.effects() else {
        panic!("{:?}", model.gather.effects());
    };
    assert_eq!(again.on_duplicate, DuplicateChoice::KeepBoth);
    assert_eq!(again.items.len(), 2);
    assert_eq!(again.parent_path.as_deref(), Some("夏日企划"));
    model.gather.take_effects();
    reduce(&mut model, GatherMessage::Again(DuplicateChoice::Replace));
    assert!(model.gather.effects().is_empty(), "处理过了，不再来一遍");
}

#[test]
fn undoing_the_batch_takes_the_sentence_away() {
    let mut model = model();
    settle(&mut model, request(1), response(&["夏日企划/a.png"], &[]));
    undone(&mut model, "op-别的");
    assert!(model.gather.outcome_in("夏日企划").is_some());
    undone(&mut model, "op-1");
    assert!(model.gather.outcome_in("夏日企划").is_none());
}

#[test]
fn one_failure_is_told_and_the_rest_stays() {
    let mut model = model();
    let mut came = response(&["夏日企划/a.png"], &[]);
    came.failed.push(GatherFailure {
        index: 1,
        name: "坏.png".into(),
        code: "download".into(),
        reason: "网站说没有".into(),
        retryable: false,
    });
    settle(&mut model, request(2), came);
    assert!(model.gather.is_fresh("夏日企划/a.png"));
    let told = outcome::trouble(&GatherResponse {
        failed: vec![GatherFailure {
            index: 0,
            name: "坏.png".into(),
            code: "download".into(),
            reason: "网站说没有".into(),
            retryable: false,
        }],
        ..response(&["夏日企划/a.png"], &[])
    });
    assert!(told.is_some_and(|told| told.contains("坏.png") && told.contains("网站说没有")));
}

#[test]
fn a_result_from_another_library_is_not_shown() {
    let mut model = model();
    model.workspace.active_repo_id = Some("另一个".into());
    settle(&mut model, request(1), response(&["夏日企划/a.png"], &[]));
    assert!(model.gather.outcome_in("夏日企划").is_none());
}

#[test]
fn something_offered_goes_where_it_was_dropped() {
    let mut model = model();
    let offered = Offered {
        text: Some("https://example.com/a.png".into()),
        ..Offered::default()
    };
    unpack(
        &mut model,
        Some("海报".into()),
        GatherMethod::WebDrop,
        offered.clone(),
    );
    assert_eq!(
        model.gather.effects(),
        [GatherEffect::Unpack {
            repo_id: REPO.into(),
            parent: Some("海报".into()),
            method: GatherMethod::WebDrop,
            offered,
        }]
    );
    model.gather.take_effects();
    unpack(&mut model, None, GatherMethod::Paste, Offered::default());
    assert!(model.gather.effects().is_empty(), "空的不收");
}
