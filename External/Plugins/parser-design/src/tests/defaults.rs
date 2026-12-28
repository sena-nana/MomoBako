//! 同步时填的资料和稿号。

use serde_json::{json, Value};

use super::builder::{LayerSpec, Psd};
use super::{call, Folder};

/// 问一批，交回每个文件的字段；没有要填的是空。
fn ask(folder: &Folder, entries: &[(&str, Value)]) -> Vec<Value> {
    let listed = entries.iter().map(|(path, metadata)| {
        json!({ "path": path, "absolutePath": folder.0.join(path), "metadata": metadata,
                "extension": path.rsplit('.').next() })
    });
    let payload = json!({ "entries": listed.collect::<Vec<_>>() });
    let answer = call("metadata.defaults.batch", payload).expect("answered");
    let answer = &answer["defaultsByPath"];
    entries
        .iter()
        .map(|(path, _)| answer[*path].clone())
        .collect()
}

#[test]
fn a_design_fills_its_fields() {
    let folder = Folder::new("fields");
    folder.put("a.psd", include_bytes!("../../samples/boards.psd"));
    let one = Psd {
        mode: 4,
        planes: vec![vec![255; 64]; 4],
        layers: vec![LayerSpec::filled("层", [0, 0, 8, 8], [1, 2, 3, 4])],
        ..Psd::default()
    };
    folder.put("b.PSD", one.build());
    let read = ask(&folder, &[("a.psd", json!({})), ("b.PSD", json!({}))]);
    assert_eq!(
        read[0],
        json!({ "format": "PSD", "width": 64, "height": 48, "tool": "Photoshop", "colorMode": "RGB",
                "artboards": 2, "requiredFonts": ["Source Han Sans CN"] })
    );
    // 没有画板、没有字体的不写这两项。
    assert_eq!(
        read[1],
        json!({ "format": "PSD", "width": 8, "height": 8, "tool": "Photoshop", "colorMode": "CMYK" })
    );
}

#[test]
fn drafts_are_numbered_and_known_files_are_not_read_again() {
    let folder = Folder::new("drafts");
    let bytes = Psd::default().build();
    for name in [
        "海报.psd",
        "海报 v2.psd",
        "海报 终稿.psd",
        "别的.psd",
        "分开/海报.psd",
    ] {
        folder.put(name, &bytes);
    }
    // 旁边别的格式不参与认稿。
    folder.put("别的 v2.txt", "");
    let known = json!({ "format": "PSD" });
    let read = ask(
        &folder,
        &[
            ("海报.psd", known.clone()),
            ("海报 v2.psd", known.clone()),
            ("海报 终稿.psd", known.clone()),
            ("别的.psd", known.clone()),
            ("分开/海报.psd", known.clone()),
            ("坏的 v3.psd", json!({ "width": 8 })),
            (
                "海报 v2.psd",
                json!({ "format": "PSD", "draftTitle": "海报" }),
            ),
        ],
    );
    // 知道格式的不再打开文件，只认稿号。
    let draft = |number: u32| json!({ "draftTitle": "海报", "draftNumber": number });
    assert_eq!(read[0], draft(1));
    assert_eq!(read[2], draft(3));
    assert_eq!((&read[3], &read[4]), (&Value::Null, &Value::Null));
    assert_eq!(read[5], json!({ "draftTitle": "坏的", "draftNumber": 3 }));
}

/// 坏文件不影响同一批里的别的，自己的稿号也照样认。
#[test]
fn a_broken_file_does_not_stop_the_batch() {
    let folder = Folder::new("broken");
    folder.put("坏 v2.psd", "8BPS 不是真的");
    folder.put("好.psd", Psd::default().build());
    folder.put("别的.txt", "x");
    for _ in 0..2 {
        let read = ask(
            &folder,
            &[
                ("坏 v2.psd", json!({})),
                ("好.psd", json!({})),
                ("别的.txt", json!({})),
            ],
        );
        assert_eq!(read[0], json!({ "draftTitle": "坏", "draftNumber": 2 }));
        assert_eq!(read[1]["width"], 8);
        assert_eq!(read[2], Value::Null);
    }
}
