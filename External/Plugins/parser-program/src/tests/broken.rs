//! 坏文件：截断的、改过字节的都不能让插件停下，数字写得再大也不能照着分配。

use serde_json::json;

use super::build::{self, png, program};
use super::{apk, Library};

/// 每种能读的文件各一份完整的。
fn samples() -> Vec<(&'static str, Vec<u8>)> {
    let msi = build::msi(
        &[("ProductName", "Foo"), ("ProductVersion", "1.0")],
        "x64",
        build::ico(16, [9, 9, 200, 255]),
    );
    let desktop = b"[Desktop Entry]\nName=Viewer\nIcon=v\n".to_vec();
    vec![
        (
            "exe",
            build::Program {
                texts: vec![("ProductName", "Foo")],
                icon: Some([1, 200, 3, 255]),
                signature: build::signature("S"),
                ..Default::default()
            }
            .build(),
        ),
        ("msi", msi),
        ("apk", apk::package()),
        (
            "deb",
            build::deb("Package: foo\nVersion: 1\n", png(32, [9, 9, 200, 255])),
        ),
        ("rpm", build::rpm(&[(1000, "bar"), (1001, "1")], 1)),
        ("pkg", build::pkg("<x><title>T</title></x>")),
        (
            "appimage",
            build::appimage(&[
                ("a.desktop", desktop),
                (".DirIcon", png(16, [9, 9, 200, 255])),
            ]),
        ),
    ]
}

/// 读一遍、画一遍，结果是什么都行，只要有回答。中断会被当成错误接住，这里要求连中断也没有。
fn survives(library: &Library, name: &str) {
    let output = json!({ "outputPath": library.0.join("out.png"), "maxEdge": 64 });
    for answer in [
        library.call("work.open", name, None, json!({})),
        library.call("work.thumbnail", name, None, output),
    ] {
        if let Err(error) = answer {
            assert!(
                !error.contains("解析中断") && !error.is_empty(),
                "{name}: {error}"
            );
        }
    }
}

#[test]
fn truncated_files_are_answered() {
    let library = Library::new("truncated");
    for (extension, bytes) in samples() {
        for part in 0..24 {
            let name = format!("t.{extension}");
            library.put(&name, &bytes[..bytes.len() * part / 24]);
            survives(&library, &name);
        }
    }
}

#[test]
fn damaged_files_are_answered() {
    let library = Library::new("damaged");
    // 固定的一串伪随机数，每次跑都一样。
    let mut state = 0x9E37_79B9u32;
    let mut next = || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        state as usize
    };
    for (extension, bytes) in samples() {
        for round in 0..120 {
            let mut bytes = bytes.clone();
            for _ in 0..1 + round % 6 {
                let at = next()
                    % bytes
                        .len()
                        .min(if round % 2 == 0 { 2048 } else { usize::MAX });
                bytes[at] = [0, 0xFF, 0x7F, next() as u8][next() % 4];
            }
            let name = format!("d.{extension}");
            library.put(&name, bytes);
            survives(&library, &name);
        }
    }
}

/// 一批里有坏文件，好的照样有答案。
#[test]
fn one_bad_file_does_not_spoil_the_batch() {
    let library = Library::new("batch");
    library.put("a.exe", "MZ garbage");
    library.put("b.exe", program("Foo", "V", "1.0"));
    library.put("c.msi", [0u8; 600]);
    let all = library.sync();
    assert_eq!(all["b.exe"]["title"], "Foo");
    assert!(all
        .get("c.msi")
        .is_none_or(|fields| fields["vendor"].is_null()));
}

/// 几百 KB 的包解开有几百 MB，到上限就停，只剩文件名说得出的。
#[test]
fn a_bomb_stops_at_the_limit() {
    let library = Library::new("bomb");
    let zeros = vec![0u8; 300 * 1024 * 1024];
    library.put("a.msix", build::zip(&[("AppxManifest.xml", zeros)]));
    let started = std::time::Instant::now();
    assert_eq!(
        library.fields("a.msix"),
        json!({ "title": "a", "platform": "Windows" })
    );
    assert!(started.elapsed().as_secs() < 10);
}
