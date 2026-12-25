//! 同步时问默认元数据，用真的子进程和平常的重启等待。

use serde_json::json;

use super::image_decoder_tests::Library;
use super::ui_call_tests::manifest;
use super::*;

/// 一个文件弄崩插件时只有它没有资料：插件重启要等的那一会儿，不能让后面的好文件被当成坏的。
#[test]
fn files_after_a_crash_still_get_their_metadata() {
    let mut manifest = manifest(
        &["readRepository", "readMetadata", "writeCandidates"],
        Value::Null,
    );
    manifest["contributes"] = json!({
        "metadataDefaults": { "action": "metadata.defaults.batch" },
    });
    let files: [(&str, &[u8]); 5] = [
        ("a.fqq", b"a"),
        ("b-crash.fqq", b"b"),
        ("c.fqq", b"c"),
        ("d.fqq", b"d"),
        ("e.fqq", b"e"),
    ];
    let library = Library::with_plugin("defaults-crash", &manifest, &files);
    let state = &library.fixture.runtime.repository_state;
    let snapshot = state.load_snapshot(&library.fixture.repo_id).unwrap();
    for (name, _) in files {
        let asset = snapshot.assets.iter().find(|asset| asset.path == name);
        let asset = asset.unwrap_or_else(|| panic!("{name} 没有入库"));
        let detail = state
            .load_asset_detail(&library.fixture.repo_id, &asset.asset_id)
            .unwrap();
        let filled = detail.metadata.iter().find(|entry| entry.key == "artist");
        let filled = filled.and_then(|entry| entry.value.as_str());
        let wanted = (!name.contains("crash")).then_some("插件填的");
        assert_eq!(filled, wanted, "{name}");
    }
}
