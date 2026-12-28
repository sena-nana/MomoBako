//! 摘要按清单声明的字段写，用仓库里真实的 `library-asmr` 清单。

use serde_json::json;

use super::*;
use crate::shell::preview_fixture::{Meta, row};
use crate::shell::view_harness::ShellHarness;
use crate::shell::{ShellPage, ShellViewModel};

fn asmr_plugin() -> PluginManifest {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../External/Plugins/library-asmr/manifest.json"
    );
    serde_json::from_str(&std::fs::read_to_string(path).expect("清单")).expect("清单 JSON")
}

fn track(metadata: Value) -> FileRow {
    let metadata: Meta = serde_json::from_value(metadata).expect("元数据");
    let mut row = row("01.mp3", &metadata);
    row.asset_kind = Some("asmr".into());
    row
}

/// 声明的字段按先后连起来，没填的跳过；别的类型和写错的声明没有摘要。
#[test]
fn the_declared_fields_are_joined() {
    let mut plugin = asmr_plugin();
    let summaries = Summaries::of(std::slice::from_ref(&plugin));
    let full = track(json!({
        "rjCode": "RJ01234567", "workTitle": "夜曲", "lyricStatus": "local",
        "progressStatus": "inProgress", "progressPercent": 40.0
    }));
    assert_eq!(
        summaries.line(&full),
        "RJ01234567 · 夜曲 · 收听中 · 40% · 有歌词"
    );
    let chosen = track(json!({ "rjCode": "RJ1", "listeningStatus": "稍后再听" }));
    assert_eq!(summaries.line(&chosen), "RJ1 · 稍后再听");
    let mut song = full.clone();
    song.asset_kind = Some("audio".into());
    assert_eq!(summaries.line(&song), "");
    plugin.contributes["libraryKind"]["summary"] = json!("rjCode");
    assert_eq!(Summaries::of(&[plugin]).line(&full), "");
}

/// 列表里的卡片在标题下多一行摘要，不看当前选中的是哪个文件；插件停用时不画。
#[test]
fn cards_carry_the_summary_while_the_plugin_is_on() {
    let mut model = ShellViewModel::for_page(ShellPage::FileList);
    model.files.rows = vec![track(
        json!({ "rjCode": "RJ01234567", "listeningStatus": "listening" }),
    )]
    .into();
    model.admin.plugins = vec![asmr_plugin()];
    // 列表是虚拟的：排一次版以后才按视口建出卡片。
    let shown = |model: &ShellViewModel| {
        let mut harness = ShellHarness::mount(model.clone());
        harness.frame();
        harness.nodes().into_iter().any(|node| {
            node.label
                .is_some_and(|label| label.to_string() == "RJ01234567 · 收听中")
        })
    };
    assert!(shown(&model));
    model.admin.plugins[0].enabled = false;
    assert!(!shown(&model));
}
