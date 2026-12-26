//! 原生预览的测试：PDF、Office、模型摘要和 OLE 文本。

use std::io::Write;

use super::super::PreviewBody;
use super::super::bridge::NativeLoad;
use super::*;

fn sample_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut archive = zip::ZipWriter::new(&mut cursor);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for (name, bytes) in entries {
            archive.start_file(*name, options).expect("entry");
            if !name.ends_with('/') {
                archive.write_all(bytes).expect("bytes");
            }
        }
        archive.finish().expect("finish");
    }
    cursor.into_inner()
}

#[test]
fn docx_extracts_text() {
    let xml = "<w:p><w:t>你好 &amp; 桃</w:t></w:p>".as_bytes();
    let docx = sample_zip(&[("word/document.xml", xml)]);
    assert_eq!(read(OFFICE_VIEW, &docx).expect("docx"), "你好 & 桃");
    assert!(read(OFFICE_VIEW, b"not-a-zip").is_err());
}

#[test]
fn pdf_extracts_uncompressed_text_and_three_mf_counts_meshes() {
    let pdf = pdf::sample(&[("", b"(MomoBako) Tj")]);
    assert!(read(PDF_VIEW, &pdf).expect("pdf").contains("MomoBako"));
    let tj = pdf::sample(&[("", b"[(Mo) 20 (moBako)] TJ")]);
    assert!(read(PDF_VIEW, &tj).expect("tj").contains("MomoBako"));
    assert!(read(PDF_VIEW, b"not-a-pdf").is_err());
    // 只有流、没有页树的文件不算有页面。
    assert!(
        read(
            PDF_VIEW,
            b"%PDF-1.4\n<< /Filter /FlateDecode >>\nstream\nxxxx\nendstream\n"
        )
        .is_err()
    );

    let xml = br#"<?xml version="1.0"?>
<model xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02">
<resources><object id="1" type="model"><mesh></mesh></object></resources>
<build><item objectid="1"/></build>
</model>"#;
    let three_mf = sample_zip(&[("3D/3dmodel.model", xml)]);
    let summary = read(MODEL_VIEW, &three_mf).expect("3mf");
    assert!(summary.contains("对象 1"), "{summary}");
    assert!(summary.contains("网格 1"), "{summary}");
    assert!(read(MODEL_VIEW, &sample_zip(&[("a.txt", b"hi")])).is_err());
}

/// 内置视图认得 PDF 和 3MF；压缩包交给插件；扩展名不分大小写、前导点去掉；认不出的不给视图。
#[test]
fn builtin_views_cover_pdf_and_three_mf_but_not_archives() {
    let view = |extension: &str| builtin_view(extension).map(|(view, _)| view);
    assert_eq!(view("PDF"), Some(PDF_VIEW));
    assert_eq!(view(".3mf"), Some(MODEL_VIEW));
    for extension in ["zip", "cbz", "7z", "rar", "cbr"] {
        assert_eq!(view(extension), None, "{extension}");
    }
    assert_eq!(view("psd"), None);
}

#[test]
fn obj_gltf_and_stl_summaries_count_structure() {
    let obj = read(MODEL_VIEW, b"o Cube\nv 0 0 0\nv 1 0 0\nf 1 2 1\n").expect("obj");
    assert!(obj.contains("Cube"));
    assert!(obj.contains("顶点 2"));
    assert!(obj.contains("面 1"));

    let gltf = br#"{"meshes":[{}],"nodes":[{},{}],"materials":[],"animations":[]}"#;
    let summary = read(MODEL_VIEW, gltf).expect("gltf");
    assert!(summary.contains("网格 1"));
    assert!(summary.contains("节点 2"));

    let mut stl = vec![0_u8; 84 + 50];
    stl[80..84].copy_from_slice(&1_u32.to_le_bytes());
    assert_eq!(read(MODEL_VIEW, &stl).expect("stl"), "STL 二进制\n三角形 1");
    assert!(read(MODEL_VIEW, b"plain").is_err());
}

#[test]
fn ole_utf16_vrm_binding_fbx_and_blend_headers() {
    let mut ole = vec![0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
    for unit in "桃箱".encode_utf16() {
        ole.extend_from_slice(&unit.to_le_bytes());
    }
    assert_eq!(read(OFFICE_VIEW, &ole).expect("ole"), "桃箱");
    assert!(
        read(
            OFFICE_VIEW,
            &[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]
        )
        .is_err()
    );

    let view = |extension: &str| builtin_view(extension).map(|(view, _)| view);
    for extension in [
        "doc", "xls", "ppt", "dot", "xlt", "pps", "dotm", "xlsb", "xltx", "xltm", "ppsx", "ppsm",
        "potx", "potm", "pot",
    ] {
        assert_eq!(view(extension), Some(OFFICE_VIEW), "{extension}");
    }
    assert!(read(OFFICE_VIEW, &sample_zip(&[("a.txt", b"hi")])).is_err());
    for extension in ["vrm", "fbx", "blend"] {
        assert_eq!(view(extension), Some(MODEL_VIEW), "{extension}");
    }

    assert!(read(MODEL_VIEW, b"glTF").is_err());

    let fbx = b"; FBX 7.4\nModel: \"Cube\"";
    let summary = read(MODEL_VIEW, fbx).expect("fbx");
    assert!(summary.contains("模型 1"), "{summary}");
    assert!(
        !summary.contains("网格") && !summary.contains("顶点"),
        "{summary}"
    );

    let binary = b"Kaydara FBX Binary";
    let summary = read(MODEL_VIEW, binary).expect("binary fbx");
    assert!(summary.contains("二进制 FBX"), "{summary}");
    assert!(
        summary.contains(&format!("{} 字节", binary.len())),
        "{summary}"
    );
    assert!(!summary.contains("网格"), "{summary}");

    let blend = b"BLENDER-v293";
    let summary = read(MODEL_VIEW, blend).expect("blend");
    assert!(summary.contains("293"), "{summary}");
    assert!(
        summary.contains(&format!("{} 字节", blend.len())),
        "{summary}"
    );
    assert!(!summary.contains("网格"), "{summary}");
    assert!(read(MODEL_VIEW, b"BLENDER").is_err());
}

#[test]
fn stale_native_result_keeps_the_current_body() {
    let mut state = super::super::InspectState::default();
    state.generation = 2;
    state.target_path = Some("a.docx".into());
    state.body = PreviewBody::Native {
        view_id: OFFICE_VIEW.into(),
        label: "Word".into(),
        content: String::new(),
    };
    note_loaded(
        &mut state,
        "a.docx".into(),
        2,
        Ok(NativeLoad::text_only("正文 1 个文件")),
    );
    assert!(
        matches!(state.body, PreviewBody::Native { ref content, .. } if content.contains("1 个文件"))
    );
    note_loaded(
        &mut state,
        "old.docx".into(),
        2,
        Ok(NativeLoad::text_only("过期")),
    );
    assert!(
        matches!(state.body, PreviewBody::Native { ref content, .. } if !content.contains("过期"))
    );
}

#[test]
fn pdf_pages_turn_and_unreadable_filters_fail() {
    let pdf = pdf::sample(&[("", b"(One) Tj"), ("", b"(Two) Tj")]);
    let loaded = super::load(PDF_VIEW, &pdf).expect("pdf");
    assert!(loaded.text.contains("1 / 2"), "{}", loaded.text);
    assert!(loaded.text.contains("One"), "{}", loaded.text);
    assert_eq!(loaded.frames.len(), 2);
    assert!(loaded.frames[0].rgba.iter().any(|byte| *byte != 255));

    let mut state = super::super::InspectState::default();
    state.generation = 1;
    state.target_path = Some("a.pdf".into());
    state.body = PreviewBody::Native {
        view_id: PDF_VIEW.into(),
        label: "PDF".into(),
        content: String::new(),
    };
    note_loaded(&mut state, "a.pdf".into(), 1, Ok(loaded));
    state.reduce(Some("repo"), super::super::InspectMessage::TurnPage(1));
    assert!(
        matches!(state.body, PreviewBody::Native { ref content, .. } if content.contains("2 / 2") && content.contains("Two"))
    );

    let ascii85 = pdf::sample(&[("/Filter /ASCII85Decode", b"-qJ&$+B3(_~>")]);
    let text = read(PDF_VIEW, &ascii85).expect("ascii85");
    assert!(text.contains("Hi"), "{text}");

    // 解不开的滤镜是这一页失败、写明原因，整份照样打开，页数和翻页都在。
    let jpx = pdf::sample(&[("/Filter /JPXDecode", b"xxxx")]);
    let text = read(PDF_VIEW, &jpx).expect("jpx");
    assert!(
        text.contains("1 / 1") && text.contains("无法解码 JPXDecode"),
        "{text}"
    );
}

#[test]
fn obj_mesh_raster_can_orbit_and_fbx_stays_a_header() {
    let obj = b"v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n";
    let loaded = super::load(MODEL_VIEW, obj).expect("obj");
    assert!(loaded.mesh.is_some());
    assert!(loaded.text.contains("顶点 3"), "{}", loaded.text);
    let before = loaded.frames[0].rgba.clone();
    assert!(before.iter().any(|byte| *byte == 70), "没有画到三角形");

    let mut state = super::super::InspectState::default();
    state.generation = 1;
    state.target_path = Some("a.obj".into());
    state.body = PreviewBody::Native {
        view_id: MODEL_VIEW.into(),
        label: "模型".into(),
        content: loaded.text.clone(),
    };
    note_loaded(&mut state, "a.obj".into(), 1, Ok(loaded));
    state.reduce(
        Some("repo"),
        super::super::InspectMessage::Orbit {
            yaw: 1.2,
            zoom: 1.0,
        },
    );
    assert!(state.has_mesh());
    assert_ne!(state.raster_rgba(), Some(before.as_slice()));
    let fbx = read(MODEL_VIEW, b"; FBX 7.4\nModel: \"Cube\"").expect("fbx");
    assert!(fbx.contains("只报告文件头"), "{fbx}");
    assert!(!fbx.contains("网格") && !fbx.contains("顶点"), "{fbx}");
}
