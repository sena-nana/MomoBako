//! 内容没读到时打开、修改文件：素材上原来的标签、备注和评分都要留着，不拿空白或旧的行当成现在的样子。

use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::tests::{asked, content, list, page, showing};
use super::*;
use crate::backend::services::repository::AssetDetail;
use crate::shell::acceptance::asset_detail;
use crate::shell::files::{BatchChange, BatchMessage};
use crate::shell::{
    FilesMessage, InspectEffect, InspectMessage, ShellMessage, ShellPage, ShellViewModel,
};

const PATH: &str = "图/5.png";

fn stored() -> BTreeMap<String, Value> {
    BTreeMap::from([
        ("tagGroups".to_string(), json!(["海报", "定稿"])),
        ("comment".to_string(), json!("原来的备注")),
        ("link".to_string(), json!("https://example.com/5")),
        ("rating".to_string(), json!(4)),
        ("artist".to_string(), json!("作者")),
    ])
}

fn detail() -> AssetDetail {
    let mut row = content("a5");
    row.metadata = stored();
    row.tags = vec!["海报".into(), "定稿".into()];
    asset_detail(&row)
}

/// 打开第五个，内容这时还没有。`stale` 时行上是重查以前读的旧内容。
fn opened(stale: bool) -> ShellViewModel {
    let mut found = list(300, 0, "v1");
    // 随清单不带内容。
    found.progress_revision = None;
    let mut model = showing(found);
    if stale {
        let mut old = content("a5");
        old.metadata = BTreeMap::from([
            ("tagGroups".to_string(), json!(["旧标签"])),
            ("comment".to_string(), json!("旧备注")),
        ]);
        old.content = RowContent::Stale;
        let row = &mut model.files.virtual_rows[5];
        let group = row.asset_group.take();
        *row = old;
        row.asset_group = group;
    }
    model.reduce(ShellMessage::Files(FilesMessage::OpenRow(PATH.into())));
    model
}

fn send(model: &mut ShellViewModel, message: InspectMessage) {
    model.reduce(ShellMessage::Inspect(message));
}

fn arrive(model: &mut ShellViewModel) {
    model.reduce(ShellMessage::AssetDetailLoaded(Ok(detail())));
    assert_eq!(model.page, ShellPage::SelectedFile);
}

/// 读内容的结果：读到了，或者没读到。
fn deliver(model: &mut ShellViewModel, ok: bool) {
    let Some(ids) = asked(model) else {
        return;
    };
    let mut found = page(&ids, "v1");
    for row in found.rows.iter_mut().filter(|row| row.path == PATH) {
        row.metadata = stored();
        row.tags = vec!["海报".into(), "定稿".into()];
    }
    let result = if ok { Ok(found) } else { Err("断了".into()) };
    let repo_id = model.workspace.active_repo_id.clone().expect("仓库");
    model.reduce(ShellMessage::Files(FilesMessage::ContentLoaded {
        repo_id,
        result,
    }));
}

fn saved(model: &mut ShellViewModel) -> BTreeMap<String, Value> {
    send(model, InspectMessage::SaveMetadata);
    let effects = model.inspect.take_effects().into_iter();
    let mut sent = effects.filter_map(|effect| match effect {
        InspectEffect::SaveMetadata { metadata, .. } => Some(metadata),
        _ => None,
    });
    sent.next().expect("要保存")
}

#[test]
fn an_unread_row_never_blanks_the_editor() {
    for stale in [false, true] {
        // 详情先到、后到，和那批内容没读到。
        for (first, ok) in [(true, true), (false, true), (true, false), (false, false)] {
            let case = format!("旧的 {stale}，详情先到 {first}，内容读到 {ok}");
            let mut model = opened(stale);
            if first {
                arrive(&mut model);
                deliver(&mut model, ok);
            } else {
                deliver(&mut model, ok);
                arrive(&mut model);
            }
            let inspect = &model.inspect;
            assert_eq!(inspect.draft_tags(), ["海报", "定稿"], "{case}");
            assert_eq!(inspect.draft_comment(), "原来的备注", "{case}");
            assert_eq!(inspect.draft_link(), "https://example.com/5", "{case}");
            assert_eq!(inspect.draft_rating(), 4, "{case}");
            assert!(!inspect.dirty(), "{case}");
            assert_eq!(inspect.facts.modified_at, "2026-10-05T10:00:00Z", "{case}");

            // 换到同一个上再选一次，也不变空。
            model.reduce(ShellMessage::Files(FilesMessage::OpenRow(PATH.into())));
            arrive(&mut model);
            send(&mut model, InspectMessage::AddTag("新的".into()));
            let sent = saved(&mut model);
            let expected = json!(["海报", "定稿", "新的"]);
            assert_eq!(sent.get("tagGroups"), Some(&expected), "{case}");
            assert_eq!(sent.len(), 1, "只写动过的：{case}");
        }
    }
}

#[test]
fn comment_and_rating_are_written_alone() {
    for stale in [false, true] {
        let mut model = opened(stale);
        arrive(&mut model);
        send(&mut model, InspectMessage::SetComment("改过".into()));
        send(&mut model, InspectMessage::SetRating(2));
        // 正在改的时候内容才到，不盖掉。
        deliver(&mut model, true);
        assert_eq!(model.inspect.draft_comment(), "改过");
        let sent = saved(&mut model);
        assert_eq!(
            sent,
            BTreeMap::from([
                ("comment".to_string(), json!("改过")),
                ("rating".to_string(), json!(2)),
            ])
        );
    }
}

/// 详情还没到就加了标签：到了以后加在原来的后面，不当成只剩这一个。
#[test]
fn a_tag_added_before_the_detail_joins_the_stored_ones() {
    for stale in [false, true] {
        let mut model = opened(stale);
        send(&mut model, InspectMessage::AddTag("新的".into()));
        arrive(&mut model);
        assert_eq!(model.inspect.draft_tags(), ["海报", "定稿", "新的"]);
        let sent = saved(&mut model);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent["tagGroups"], json!(["海报", "定稿", "新的"]));
    }
}

/// 预览页的字段行和补全照详情比，不照空白行。
#[test]
fn fields_of_an_unread_row_come_from_the_detail() {
    let mut model = opened(false);
    arrive(&mut model);
    let metadata = crate::shell::inspect_metadata_view::current_card_metadata(&model);
    assert_eq!(metadata.get("artist"), Some(&json!("作者")));
}

/// 批量加标签由后端加在原来的上面；空白行不当场写上半截的标签。
#[test]
fn a_batch_edit_leaves_unread_rows_unread() {
    let mut model = showing(list(300, 0, "v1"));
    model.files.selected = vec!["图/3.png".into(), PATH.into()];
    let batch = |message| ShellMessage::Files(FilesMessage::Batch(message));
    let change = BatchChange::AddTag("新的".into());
    model.reduce(batch(BatchMessage::Apply(change)));
    let repo_id = model.workspace.active_repo_id.clone().expect("仓库");
    let outcome = crate::shell::BatchOutcome {
        operation_id: None,
        changed: vec!["a3".into(), "a5".into()],
        failures: Vec::new(),
    };
    model.reduce(batch(BatchMessage::Finished {
        repo_id,
        result: Ok(outcome),
    }));
    let row = &model.files.virtual_rows[5];
    assert!(row.blank() && row.tags.is_empty() && !row.metadata.contains_key("tagGroups"));
}

/// 没读到内容的手动组也认得出来，不会再合成一次；整个文件夹改回普通的，层数照路径算。
#[test]
fn unread_groups_and_whole_folders_keep_what_they_are() {
    let mut found = list(300, 1, "v1");
    found.groups[0].key = r#"["manual","g1"]"#.into();
    found.rows[9].work_folder = Some("图".into());
    let mut model = showing(found);
    model.files.selected = (0..3).map(|index| format!("图/{index}.png")).collect();
    let ctx = FileContext::from_model(&model);
    let title = model.files.group_title(&ctx);
    assert_eq!(title, Some(("g1".to_string(), "第 0 组".to_string())));

    let message = BatchMessage::WholeFolder {
        path: "图/9.png".into(),
        whole: false,
    };
    model.reduce(ShellMessage::Files(FilesMessage::Batch(message)));
    let effects = model.files.take_effects().into_iter();
    let mut sent = effects.filter_map(|effect| match effect {
        FilesEffect::BatchMetadata {
            change: BatchChange::Fields(patches),
            ..
        } => Some(patches),
        _ => None,
    });
    let patches = sent.next().expect("要写");
    assert_eq!(patches["a9"]["folderLevels"], json!(-1));
}
