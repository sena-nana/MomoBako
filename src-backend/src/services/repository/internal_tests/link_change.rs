//! 批量改来源网址：先看和真改说的一样，整批能撤，不碰没有来源的。

use super::operation::undo_operation;
use super::revision::edit;
use super::*;

#[test]
fn addresses_change_together_as_previewed_and_come_back_together() {
    let (state, root, repo_root, _thumbnail_root) = create_test_state("link-change");
    let names = ["a.png", "b.png", "c.png", "d.png"];
    for name in names {
        fs::write(repo_root.join(name), name).expect("test file should be written");
    }
    let repo_id = create_repository_for_path(&state, &repo_root);
    let ids = names.map(|name| asset_id_for_test_path(&state, &repo_id, name));
    let edit = |id: &str, key: &str, value: &str| {
        edit(&state, &repo_id, id, key, serde_json::json!(value));
    };
    edit(&ids[0], "link", "https://old.test/1");
    edit(&ids[1], "sourceUrl", "https://old.test/2");
    edit(&ids[3], "link", "https://other.test/old.test");
    let addresses = || {
        names.map(|name| {
            let metadata = metadata_for_asset_path(&state, &repo_id, name);
            let text = |key: &str| metadata.get(key).and_then(|value| value.as_str());
            let address = text("sourceUrl").or_else(|| text("link"));
            address.unwrap_or_default().to_string()
        })
    };
    let before = addresses();
    let change = |link: LinkChange| {
        let preview = state
            .preview_link_change(LinkChangePreviewRequest {
                repo_id: repo_id.clone(),
                asset_ids: ids.to_vec(),
                link: link.clone(),
            })
            .expect("preview");
        assert_eq!(addresses(), before, "看一眼不能写东西");
        let done = state
            .update_metadata_batch(MetadataBatchRequest {
                repo_id: repo_id.clone(),
                asset_ids: ids.to_vec(),
                rating: None,
                adopt_candidates: false,
                add_tags: Vec::new(),
                remove_tags: Vec::new(),
                patches: Vec::new(),
                group: None,
                link: Some(link),
                source: None,
            })
            .expect("batch");
        let counted = (
            done.updated.len(),
            done.unchanged_asset_ids.len(),
            done.failures.len(),
        );
        assert_eq!(
            counted,
            (preview.changed, preview.unchanged, preview.refused)
        );
        (preview, done)
    };

    let (preview, done) = change(LinkChange::Replace {
        from: "https://old.test".into(),
        to: "https://new.test/works".into(),
    });
    assert_eq!((preview.changed, preview.unchanged), (2, 2));
    assert_eq!(
        preview.samples[1].after.as_deref(),
        Some("https://new.test/works/2")
    );
    let expected = ["https://new.test/works/1", "https://new.test/works/2", ""];
    assert_eq!(addresses()[..3], expected);
    undo_operation(&state, &repo_id, &done.operation_id.expect("operation"));
    assert_eq!(addresses(), before);

    // 换出来不是网址的单独失败，别的照改。
    let (preview, done) = change(LinkChange::Replace {
        from: "https://other.test".into(),
        to: "other".into(),
    });
    assert_eq!(preview.refused, 1);
    assert!(preview.samples[3].error.is_some());
    assert_eq!(done.operation_id, None);
    assert_eq!(addresses(), before);

    let (_, done) = change(LinkChange::Set {
        address: "https://one.test".into(),
        add_missing: false,
    });
    assert_eq!(addresses()[2], "");
    undo_operation(&state, &repo_id, &done.operation_id.expect("operation"));
    let (_, done) = change(LinkChange::Set {
        address: "https://one.test".into(),
        add_missing: true,
    });
    assert_eq!(addresses(), ["https://one.test"; 4]);
    undo_operation(&state, &repo_id, &done.operation_id.expect("operation"));
    let (_, done) = change(LinkChange::Clear);
    assert_eq!(addresses(), [""; 4]);
    undo_operation(&state, &repo_id, &done.operation_id.expect("operation"));
    assert_eq!(addresses(), before);

    drop(state);
    fs::remove_dir_all(root).expect("test root should be removed");
}
