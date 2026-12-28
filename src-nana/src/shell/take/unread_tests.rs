//! 全选以后没读到内容的：估大小问后端，在线的交出去以前现取下载办法。

use super::unread::{OnlineLookup, settle};
use super::*;
use crate::backend::services::repository::GroupShape;
use crate::shell::files::content_tests::{content, list, showing};
use crate::shell::{FilesMessage, ShellViewModel};

fn everything(online: bool) -> ShellViewModel {
    let mut found = list(300, 0, "v1");
    for row in &mut found.rows {
        row.online = online;
    }
    let mut model = showing(found);
    model.reduce(ShellMessage::Files(FilesMessage::SelectAll));
    model.take.take_effects();
    model
}

#[test]
fn the_size_of_an_unread_selection_is_counted_by_the_host() {
    let mut model = everything(false);
    assert!(
        !ExportView::card(&model).estimate.is_empty(),
        "不转就是原样"
    );
    model.settings.export.format = Some("jpeg".into());
    settle(&mut model);
    let Some(TakeEffect::Count {
        generation,
        request,
    }) = model.take.take_effects().pop()
    else {
        panic!("没有请后端数");
    };
    assert_eq!(request.asset_ids.len(), 300);
    assert_eq!(ExportView::card(&model).estimate, "", "数好以前不写");
    settle(&mut model);
    assert!(model.take.take_effects().is_empty(), "只问一次");
    let shape = GroupShape {
        extension: "png".into(),
        folder: false,
        width: 1000,
        height: 1000,
        files: 300,
        bytes: 1,
    };
    let result = Ok(GroupsSummary {
        files: 300,
        bytes: 1,
        shapes: vec![shape],
    });
    reduce(&mut model, TakeMessage::Counted { generation, result });
    assert!(ExportView::card(&model).estimate.starts_with("约 "));

    // 换到路径一样的另一个资源库：那边数出来的不算这边的。
    model.workspace.active_repo_id = Some("另一个".into());
    settle(&mut model);
    assert_eq!(ExportView::card(&model).estimate, "");
    let Some(TakeEffect::Count { request, .. }) = model.take.take_effects().pop() else {
        panic!("没有重新数");
    };
    assert_eq!(request.repo_id, "另一个");
}

/// 在线的先读内容再算下载办法；读不到的照样交给后端说明原因。
#[test]
fn unread_online_entries_are_looked_up_before_they_are_taken() {
    let model = everything(true);
    let picks = picks(&model, model.files.selected_paths());
    assert!(picks.iter().all(|pick| pick.unread && !pick.unreachable()));
    let online = OnlineLookup::of(&model, &picks).expect("要现取");
    let mut request = TakeRequest {
        repo_id: "repo".into(),
        items: items(&picks),
        groups: None,
        convert: None,
        picture: false,
        target: TakeTarget::Staging,
        urgent: false,
    };
    let read = std::cell::RefCell::new(0);
    online.fill(
        &mut request,
        || false,
        |ids| {
            *read.borrow_mut() += ids.len();
            Ok(ids.iter().map(|id| content(id)).collect())
        },
    );
    assert_eq!(*read.borrow(), 300);
    assert!(request.items.iter().all(|item| item.asset_id.is_some()));
    online.fill(&mut request, || false, |_| Err("断了".into()));
    assert_eq!(request.items.len(), 300);
}

/// 没数成再数两次，还不成就放下；换了选择重新算。
#[test]
fn a_failed_count_is_tried_again() {
    let mut model = everything(false);
    model.settings.export.format = Some("jpeg".into());
    let fail = |model: &mut ShellViewModel| {
        let mut asks = 0;
        loop {
            settle(model);
            let Some(TakeEffect::Count { generation, .. }) = model.take.take_effects().pop() else {
                return asks;
            };
            asks += 1;
            let result = Err("断了".to_string());
            reduce(model, TakeMessage::Counted { generation, result });
        }
    };
    assert_eq!(fail(&mut model), 3);
    assert_eq!(fail(&mut model), 0, "放下了");
    model.files.selected.pop();
    assert_eq!(fail(&mut model), 3);
}

/// 取消以后不再读后面的。
#[test]
fn cancelling_stops_the_online_lookup() {
    let mut model = everything(true);
    model.files.selected.truncate(1);
    let picks = picks(&model, model.files.selected_paths());
    let online = OnlineLookup::of(&model, &picks).expect("要现取");
    let mut request = TakeRequest {
        repo_id: "repo".into(),
        items: items(&picks),
        groups: None,
        convert: None,
        picture: false,
        target: TakeTarget::Staging,
        urgent: false,
    };
    online.fill(&mut request, || true, |_| panic!("取消了还在读"));
}
