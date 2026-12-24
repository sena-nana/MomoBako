//! 混放验收：图片、音频、视频和番剧放在同一个文件夹里，按 `docs/product.md` 的六条标准走一遍图片。
//! 第六条（进度）只管要连续看、听、读的类型，图片不适用。
//!
//! 用真的插件包、插件宿主、同步、缩略图和预览解码，不用替身，所以要先打好插件包：
//!
//! ```text
//! yarn plugins:build:dev && yarn plugins:package
//! cargo test -p momobako-nana --lib mixed_library -- --ignored
//! ```
//!
//! 会改当前目录、装上进程里唯一的插件宿主，只能单独跑，平时跳过。`MOMOBAKO_SAMPLE_DIR` 可以另给一个样本文件夹，
//! 里面的文件也放进去，并逐个打印结果。

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use image::{DynamicImage, ExtendedColorType, ImageEncoder, ImageFormat, Rgba, RgbaImage};

use crate::backend::services::mutsuki_runner::{RepositoryCreate, RepositorySync};
use crate::backend::services::repository::{
    EntryScope, FacetFilter, FacetRequest, FileBrowserEntry, FileBrowserRequest, GroupRequest,
    MetadataUpdateRequest, RepositoryMutationRequest, SmartFolderFilter, SyncRequest,
    ThumbnailRequest,
};
use crate::dispatch::inspect::{QueryImageSource, load_image_preview};
use crate::services::NativeServices;
use crate::shell::ShellMessage;

const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");

/// 小端 TIFF 头加两张标签表：主表是方向 6（顺时针转 90 度）、厂商和型号，子表是拍摄时间。
fn photo_exif() -> Vec<u8> {
    let entry = |tag: u16, kind: u16, count: u32, value: u32| {
        let mut bytes = [tag.to_le_bytes(), kind.to_le_bytes()].concat();
        bytes.extend(count.to_le_bytes());
        bytes.extend(value.to_le_bytes());
        bytes
    };
    let (maker, model, clock) = (b"SONY\0\0", b"ILCE-7M4\0\0", b"2026:05:01 10:20:30\0");
    // 主表从 8 开始：2 字节条数、4 条、4 字节结尾；子表紧跟着，只有 1 条；文字排在最后。
    let sub = 8 + 2 + 4 * 12 + 4;
    let texts = sub + 2 + 12 + 4;
    [
        b"II*\0\x08\0\0\0\x04\0".to_vec(),
        entry(0x010F, 2, 6, texts),
        entry(0x0110, 2, 10, texts + 6),
        entry(0x0112, 3, 1, 6),
        entry(0x8769, 4, 1, sub),
        vec![0; 4],
        vec![1, 0],
        entry(0x9003, 2, 20, texts + 16),
        vec![0; 4],
        maker.to_vec(),
        model.to_vec(),
        clock.to_vec(),
    ]
    .concat()
}

/// 尼康 RAW 的样子：标签在开头，后面是 1200×800 的预览 JPEG。
fn raw_photo() -> Vec<u8> {
    let mut bytes = photo_exif();
    let shown = image::RgbImage::from_fn(1200, 800, |x, _| {
        image::Rgb(if x < 600 {
            [220, 40, 40]
        } else {
            [40, 40, 220]
        })
    });
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 90)
        .write_image(&shown, 1200, 800, ExtendedColorType::Rgb8)
        .expect("写预览图");
    bytes.extend(jpeg);
    bytes
}

fn write_samples(root: &Path) {
    let picture = DynamicImage::ImageRgba8(RgbaImage::from_fn(120, 80, |x, _| {
        if x < 60 {
            Rgba([220, 40, 40, 255])
        } else {
            Rgba([40, 40, 220, 255])
        }
    }));
    for name in ["a.png", "b.webp", "c.gif", "d.bmp", "e.tif", "g.ico"] {
        let format = ImageFormat::from_path(name).expect("认得的扩展名");
        picture
            .save_with_format(root.join(name), format)
            .expect("写样图");
    }
    let rgb = picture.to_rgb8();
    let mut photo = Vec::new();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut photo, 95);
    encoder.set_exif_metadata(photo_exif()).expect("写 EXIF");
    encoder
        .write_image(&rgb, 120, 80, ExtendedColorType::Rgb8)
        .expect("写照片");
    fs::write(root.join("照片.jpg"), photo).expect("写照片");
    fs::write(
        root.join("图标.svg"),
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 12"><path d="M0 0h12v12H0z"/></svg>"##,
    )
    .expect("写 SVG");
    // 交给解码插件的：HEIC、AVIF 用插件自己的样图，相机 RAW 是一份 TIFF 标签后面跟着预览图。
    let decoded = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../External/Plugins/decoder-image/src/tests/fixtures"
    );
    for (from, to) in [("plain.heic", "h.heic"), ("clear.avif", "i.avif")] {
        fs::copy(Path::new(decoded).join(from), root.join(to)).expect("放样图");
    }
    fs::write(root.join("j.nef"), raw_photo()).expect("写 RAW");
    fs::write(
        root.join("坏图.heic"),
        b"\0\0\0\x18ftypheic\0\0\0\0heicmif1",
    )
    .expect("写坏图");
    fs::write(root.join("坏图.png"), b"\x89PNG\r\n\x1a\nbroken").expect("写坏图");
    fs::copy(format!("{FIXTURES}/tone.flac"), root.join("tone.flac")).expect("放音频");
    fs::copy(format!("{FIXTURES}/clip.avi"), root.join("clip.avi")).expect("放视频");
    fs::write(root.join("[组] 某番 - 01 [1080p].mkv"), b"episode").expect("放番剧");
}

fn entries(
    services: &NativeServices,
    repo_id: &str,
    folder: &str,
) -> BTreeMap<String, FileBrowserEntry> {
    let snapshot = services
        .file_browser
        .get_file_browser(FileBrowserRequest {
            repo_id: repo_id.into(),
            directory_path: Some(folder.into()),
            include_tree: Some(false),
            special_location: None,
            offset: None,
            limit: None,
            sort: None,
        })
        .expect("读目录");
    snapshot
        .entries
        .into_iter()
        .map(|entry| (entry.path.clone(), entry))
        .collect()
}

#[test]
#[ignore = "要先打好插件包，见文件注释"]
fn pictures_meet_the_six_criteria_beside_other_kinds() {
    let packages = Path::new(env!("CARGO_MANIFEST_DIR")).join("../External/Plugins/.packages");
    let root = std::env::temp_dir().join(format!("momobako-mixed-{}", std::process::id()));
    let (plugins, folder) = (
        root.join(".service-data/plugins/builtin"),
        root.join("素材"),
    );
    fs::create_dir_all(&plugins).expect("插件目录");
    fs::create_dir_all(&folder).expect("素材文件夹");
    for package in fs::read_dir(&packages).expect("先打好插件包") {
        let package = package.expect("插件包");
        fs::copy(package.path(), plugins.join(package.file_name())).expect("放插件包");
    }
    write_samples(&folder);
    // 比同步时交给解析器的一批（64 个）多，看分批后有没有漏。
    let many = folder.join("一批");
    fs::create_dir_all(&many).expect("子文件夹");
    for index in 0..70 {
        let name = many.join(format!("{index}.png"));
        fs::copy(folder.join("a.png"), name).expect("放一批图");
    }
    let extra = std::env::var_os("MOMOBAKO_SAMPLE_DIR");
    for sample in extra
        .iter()
        .flat_map(|dir| fs::read_dir(dir).expect("样本文件夹"))
    {
        let sample = sample.expect("样本");
        fs::copy(sample.path(), folder.join(sample.file_name())).expect("放样本");
    }
    std::env::set_current_dir(&root).expect("服务目录落在临时目录");
    let services = NativeServices::start().expect("启动服务");
    let repo_id = "mixed".to_string();
    services
        .tasks
        .run::<RepositoryCreate>(RepositoryMutationRequest {
            repo_id: Some(repo_id.clone()),
            name: "混放".into(),
            path: folder.to_string_lossy().into_owned(),
            backend_plugin_id: None,
            backend_config: None,
            skip_initial_sync: false,
        })
        .expect("建资源库");

    // 1 识别：每个文件各记自己的类型。
    let listed = entries(&services, &repo_id, "");
    let kind = |path: &str| listed[path].asset_kind.as_deref();
    let pictures = [
        "a.png",
        "b.webp",
        "c.gif",
        "d.bmp",
        "e.tif",
        "g.ico",
        "照片.jpg",
        "图标.svg",
        "h.heic",
        "i.avif",
        "j.nef",
    ];
    for path in pictures.iter().chain(&["坏图.png", "坏图.heic"]) {
        assert_eq!(kind(path), Some("image"), "{path}");
    }
    assert_eq!(kind("tone.flac"), Some("audio"));
    assert_eq!(kind("clip.avi"), Some("video"));
    // 番剧要有 Bangumi 编号或字幕组才认得出，刚放进来时按视频算。
    assert_eq!(kind("[组] 某番 - 01 [1080p].mkv"), Some("video"));

    // 2 缩略图、5 预览：都从真的文件生成。
    for (path, entry) in &listed {
        if entry.asset_kind.as_deref() != Some("image") {
            continue;
        }
        let thumbnail = services.file_browser.ensure_thumbnail(ThumbnailRequest {
            repo_id: repo_id.clone(),
            path: path.clone(),
            action: None,
            source_path: None,
            source_url: None,
            image_bytes: None,
            media_type: None,
        });
        let thumbnail = thumbnail.expect("缩略图请求").thumbnail_path;
        // 和打开全屏预览走同一条路。
        let source = QueryImageSource {
            query: services.repository_query.clone(),
        };
        let ShellMessage::PreviewPixelsLoaded {
            pixels: preview, ..
        } = load_image_preview(&source, repo_id.clone(), path.clone())
        else {
            panic!("{path} 没有交回预览");
        };
        if extra.is_some() {
            println!(
                "{path:<14} 缩略图 {} 预览 {} 宽 {:?} 色 {:?}",
                thumbnail.is_some(),
                preview.as_ref().map_or_else(Clone::clone, |shown| format!(
                    "{}x{}",
                    shown.width, shown.height
                )),
                entry.metadata.get("width"),
                entry.metadata.get("color"),
            );
            if let (Some(from), Some(dir)) = (&thumbnail, std::env::var_os("MOMOBAKO_SAMPLE_OUT")) {
                fs::copy(from, Path::new(&dir).join(format!("{path}.jpg"))).expect("留下缩略图");
            }
        }
        // 照片存的是左红右蓝、方向 6，摆正后是上红下蓝。
        if path == "照片.jpg" && extra.is_none() {
            let shown = preview.as_ref().expect("预览");
            assert_eq!((shown.width, shown.height), (80, 120));
            let at = |y: u32| (y * 80 + 40) as usize * 4;
            let small = image::open(thumbnail.as_ref().expect("缩略图")).expect("缩略图能读");
            assert!(small.height() > small.width());
            let small = small.to_rgb8();
            for (y, reddish) in [(20, true), (100, false)] {
                let below = small.height() * y / 120;
                let dot = small.get_pixel(small.width() / 2, below).0;
                assert_eq!(shown.rgba[at(y)] > shown.rgba[at(y) + 2], reddish);
                assert_eq!(dot[0] > dot[2], reddish);
            }
        }
        if pictures.contains(&path.as_str()) {
            assert!(thumbnail.is_some(), "{path} 没有缩略图");
            assert!(preview.is_ok(), "{path} 不能预览：{:?}", preview.err());
        }
    }

    // 3 信息：放进来就有尺寸和拍摄信息，没有经过「读取」；坏图只是没有，不影响别的。
    let photo = &listed["照片.jpg"].metadata;
    assert_eq!(photo["width"], 80, "竖着拍的照片宽高已经对调");
    assert_eq!(photo["height"], 120);
    assert_eq!(photo["shotAt"], "2026/05/01 10:20:30");
    assert_eq!(photo["camera"], "SONY ILCE-7M4");
    assert!(!listed["坏图.png"].metadata.contains_key("width"));
    let raw = &listed["j.nef"].metadata;
    assert_eq!(raw["shotAt"], "2026/05/01 10:20:30");
    assert_eq!(raw["orientation"], "纵向");
    for path in pictures
        .iter()
        .filter(|path| !path.ends_with(".svg") && !path.ends_with(".nef"))
    {
        assert!(listed[*path].metadata.contains_key("width"), "{path}");
    }
    // 插件解的图，颜色跟着缩略图来。
    let after = entries(&services, &repo_id, "");
    for path in pictures {
        let metadata = &after[path].metadata;
        assert!(
            metadata.contains_key("color") || metadata.contains_key("thumbnailPalette"),
            "{path}"
        );
    }

    let batch = entries(&services, &repo_id, "一批");
    assert_eq!(batch.len(), 70);
    assert!(
        batch
            .values()
            .all(|entry| entry.metadata.contains_key("width"))
    );

    // 4 视图和筛选：用 `library-image` 清单里声明的那些，每个分组视图都分得出组、每个筛选项都有取值。
    let manifest = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../External/Plugins/library-image/manifest.json"
    );
    let manifest = fs::read(manifest).expect("图片库清单");
    let manifest: serde_json::Value = serde_json::from_slice(&manifest).expect("清单格式");
    let declared = &manifest["contributes"]["libraryKind"];
    let names = |list: &serde_json::Value| -> Vec<String> {
        serde_json::from_value(list.clone()).unwrap_or_default()
    };
    let scope = |camera: Option<&str>| EntryScope {
        repo_id: repo_id.clone(),
        filter: SmartFolderFilter {
            asset_kinds: Some(vec!["image".into()]),
            facet_filters: camera.map(|camera| {
                vec![FacetFilter {
                    key: "camera".into(),
                    values: vec![camera.into()],
                }]
            }),
            ..Default::default()
        },
        extensions: None,
    };
    let mut grouped = 0;
    for view in declared["views"].as_array().expect("声明的视图") {
        let group_by = names(&view["groupBy"]);
        if group_by.is_empty() {
            continue;
        }
        let groups = services
            .repository_query
            .load_groups(GroupRequest {
                scope: scope(None),
                group_by: group_by.clone(),
                ..Default::default()
            })
            .expect("分组视图");
        assert!(!groups.groups.is_empty(), "{group_by:?} 没有组");
        grouped += 1;
    }
    assert!(grouped >= 2, "时间线和相机");
    let facets = |fields: Vec<String>, camera| {
        let request = FacetRequest {
            scope: scope(camera),
            fields,
            limit: None,
        };
        let found = services.repository_query.load_facets(request);
        found.expect("筛选项")
    };
    // 样图没有写镜头和许可，这两项没有取值。
    let fields: Vec<_> = names(&declared["facets"])
        .into_iter()
        .filter(|field| !["lens", "license"].contains(&field.as_str()))
        .collect();
    assert_eq!(fields.len(), 3, "{fields:?}");
    let all = facets(fields.clone(), None);
    assert!(all.total >= pictures.len());
    for (facet, field) in all.facets.iter().zip(&fields) {
        assert!(!facet.values.is_empty(), "{field} 没有取值");
    }
    if extra.is_none() {
        // JPEG 和 RAW 各一张。
        assert_eq!(facets(fields, Some("SONY ILCE-7M4")).total, 2);
    }

    // 用户改过的值，再同步也不动。
    let asset_id = listed["照片.jpg"].asset_id.clone().expect("素材编号");
    let detail = services
        .repository_query
        .get_asset_detail(repo_id.clone(), asset_id.clone())
        .expect("详情");
    services
        .repository_query
        .update_asset_metadata(MetadataUpdateRequest {
            repo_id: repo_id.clone(),
            asset_id,
            expected_version: detail.summary.version,
            metadata: BTreeMap::from([("camera".into(), "我的相机".into())]),
            source: None,
        })
        .expect("改相机");
    services
        .tasks
        .run::<RepositorySync>(SyncRequest {
            repo_id: repo_id.clone(),
        })
        .expect("再同步");
    let kept = &entries(&services, &repo_id, "")["照片.jpg"].metadata;
    assert_eq!(kept["camera"], "我的相机");
    assert_eq!(kept["shotAt"], "2026/05/01 10:20:30");

    drop(services);
    let _ = fs::remove_dir_all(root);
}
