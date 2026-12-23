//! 按目录里的文件认资源库类型，用仓库里真实的插件清单。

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

fn row(metadata: Value) -> FileRow {
    let entry = json!({
        "path": "a", "name": "a", "kind": "file", "thumbnailCustom": false, "tags": [],
        "aliasPaths": [], "isVirtual": false, "metadata": metadata,
    });
    FileRow::from_entry(&serde_json::from_value(entry).expect("条目"))
}

/// 填了艺术家、专辑的是音乐，列和排序字段都只取有值的；只有通用字段的目录没有类型。
#[test]
fn the_kind_with_most_filled_fields_wins() {
    let plugins = ["library-image", "library-audio", "library-asmr"].map(plugin);
    let songs = [
        row(json!({ "title": "甲", "rating": 3, "artist": "歌手", "genre": "" })),
        row(json!({ "album": "专辑", "trackNumber": 2, "durationMs": 1000 })),
    ];
    let fields = library_fields(&plugins, &songs);
    assert_eq!(
        fields.columns,
        ["artist", "album", "trackNumber", "durationMs"]
    );
    assert_eq!(fields.sorts, ["album", "trackNumber", "durationMs"]);

    let images = [row(json!({ "width": 10, "height": 10 }))];
    assert_eq!(
        library_fields(&plugins, &images).columns,
        ["width", "height"]
    );
    let plain = [row(json!({ "title": "甲", "rating": 3 }))];
    assert_eq!(library_fields(&plugins, &plain), LibraryFields::default());
}

/// 元数据写明类型时按写明的；停用的插件不参与。
#[test]
fn a_stated_kind_wins_and_disabled_plugins_are_ignored() {
    let mut plugins = ["library-audio", "library-asmr"].map(plugin);
    let works = [row(json!({
        "libraryKind": "asmr", "circle": "社团", "artist": "歌手", "album": "专辑", "year": 2020
    }))];
    assert_eq!(library_fields(&plugins, &works).columns, ["circle"]);
    plugins[1].enabled = false;
    assert_eq!(
        library_fields(&plugins, &works).columns,
        ["artist", "album", "year"]
    );
}
