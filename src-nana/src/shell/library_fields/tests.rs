//! 按各素材的类型给出列和排序字段，用仓库里真实的插件清单。

use std::path::Path;

use serde_json::json;

use super::*;

fn plugin(name: &str) -> PluginManifest {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../External/Plugins")
        .join(name)
        .join("manifest.json");
    serde_json::from_str(&std::fs::read_to_string(path).expect("清单")).expect("清单 JSON")
}

fn row(kind: &str, metadata: Value) -> FileRow {
    let entry = json!({
        "path": "a", "name": "a", "kind": "file", "thumbnailCustom": false, "tags": [],
        "aliasPaths": [], "isVirtual": false, "metadata": metadata, "assetKind": kind,
    });
    FileRow::from_entry(&serde_json::from_value(entry).expect("条目"))
}

/// 列和排序字段只取自己类型声明过、又有值的；只有通用字段时没有列。
#[test]
fn a_kind_shows_its_own_filled_fields() {
    let plugins = ["library-image", "library-audio", "library-asmr"].map(plugin);
    let songs = [
        row(
            "audio",
            json!({ "title": "甲", "rating": 3, "artist": "歌手", "genre": "", "width": 9 }),
        ),
        row(
            "audio",
            json!({ "album": "专辑", "trackNumber": 2, "durationMs": 1000 }),
        ),
    ];
    let fields = library_fields(&plugins, &songs);
    assert_eq!(
        fields.columns,
        ["artist", "album", "trackNumber", "durationMs"]
    );
    assert_eq!(fields.sorts, ["album", "trackNumber", "durationMs"]);
    let plain = [row("audio", json!({ "title": "甲", "rating": 3 }))];
    assert!(library_fields(&plugins, &plain).columns.is_empty());
}

/// 混着几种类型时，素材多的类型的字段在前，少的也列出来；停用插件的类型不参与。
#[test]
fn mixed_folders_list_the_fields_of_every_kind() {
    let mut plugins = ["library-image", "library-audio"].map(plugin);
    let mixed = [
        row("image", json!({ "width": 10, "height": 10 })),
        row("audio", json!({ "artist": "歌手" })),
        row("audio", json!({ "album": "专辑", "height": 3 })),
        row("unknown", json!({ "year": 2020 })),
    ];
    assert_eq!(
        library_fields(&plugins, &mixed).columns,
        ["artist", "album", "width", "height"]
    );
    plugins[1].enabled = false;
    assert_eq!(
        library_fields(&plugins, &mixed).columns,
        ["width", "height"]
    );
}
