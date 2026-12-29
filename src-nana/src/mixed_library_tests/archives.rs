//! 混放验收里压缩包的那一半：一个有图的 ZIP 里套着另一个、一个连文件名都加密的 7z、两套分卷（一套缺一卷），还有一个坏的。

use std::fs;
use std::io::{Cursor, Write};
use std::path::Path;

use super::{FIXTURES, Library, library_kind, names};
use crate::backend::services::mutsuki_runner::EntryGather;
use crate::backend::services::repository::{
    ArchiveBrowseRequest, ArchiveBrowseResponse, ArchiveUnlockRequest, Condition, EntryScope,
    FacetRequest, FileReadRequest, GatherMethod, GatherRequest, GatherSource, GroupRequest,
};

const FOLDER: &str = "压缩包";
const PACK: &str = "压缩包/素材.zip";
const LOCKED: &str = "压缩包/样片.7z";
const FIRST: &str = "压缩包/分卷.zip.001";
const GAP: &str = "压缩包/缺卷.zip.001";
const BROKEN: &str = "压缩包/坏的.zip";
/// 夹具 `locked.7z` 的密码。
const PASSWORD: &str = "潮位2026";
const NOTE: &str = "贴图可以商用，署名就行。\n";

fn zip_of(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    for (name, body) in files {
        writer.start_file(*name, options).expect("条目");
        writer.write_all(body).expect("写条目");
    }
    writer.finish().expect("写 ZIP").into_inner()
}

/// 一张单色的图。
fn picture(color: [u8; 3]) -> Vec<u8> {
    let mut bytes = Cursor::new(Vec::new());
    image::RgbImage::from_pixel(240, 180, image::Rgb(color))
        .write_to(&mut bytes, image::ImageFormat::Png)
        .expect("画图");
    bytes.into_inner()
}

pub(super) fn write_samples(root: &Path) {
    fs::create_dir_all(root.join(FOLDER)).expect("建文件夹");
    let write = |path: &str, bytes: &[u8]| fs::write(root.join(path), bytes).expect("写压缩包");
    let inner = zip_of(&[("岸线.txt", "岸线\n".as_bytes())]);
    let pack = zip_of(&[
        ("贴图/红.png", &picture([200, 40, 40])),
        ("贴图/蓝.png", &picture([40, 60, 200])),
        ("说明.txt", NOTE.as_bytes()),
        ("套着.zip", &inner),
    ]);
    write(PACK, &pack);
    fs::copy(format!("{FIXTURES}/locked.7z"), root.join(LOCKED)).expect("放 7z");
    let third = pack.len().div_ceil(3);
    for (at, part) in pack.chunks(third).enumerate() {
        write(&format!("压缩包/分卷.zip.{:03}", at + 1), part);
        // 第二卷丢了。
        if at != 1 {
            write(&format!("压缩包/缺卷.zip.{:03}", at + 1), part);
        }
    }
    write(BROKEN, b"PK\x03\x04 not a zip");
}

fn browse(library: &Library, path: &str) -> Result<ArchiveBrowseResponse, String> {
    let browser = &library.services.file_browser;
    browser.browse_archive(ArchiveBrowseRequest {
        repo_id: library.repo_id.clone(),
        path: path.into(),
        query: None,
        sort: None,
        offset: None,
        limit: None,
    })
}

/// 列出来的名字。
fn inside(library: &Library, path: &str) -> Vec<String> {
    let page = browse(library, path).unwrap_or_else(|error| panic!("{path}：{error}"));
    assert_eq!(page.locked, None, "{path}");
    let entries = page.snapshot.entries.into_iter();
    entries.map(|entry| entry.name).collect()
}

pub(super) fn check(library: &Library) {
    let query = &library.services.repository_query;
    let repo_id = library.repo_id.clone();
    let listed = library.entries(FOLDER);

    // 1 识别：坏的和分卷也算压缩包，一套分卷是一组，少哪一卷写得出。
    for path in [PACK, LOCKED, FIRST, GAP, BROKEN] {
        let kind = listed[path].asset_kind.as_deref();
        assert_eq!(kind, Some("archive"), "{path}");
    }
    let group = |path: &str| listed[path].asset_group.clone().expect("成一组");
    assert_eq!(
        (group(FIRST).count, group(FIRST).missing),
        (3, Vec::<i64>::new())
    );
    assert_eq!((group(GAP).count, group(GAP).missing), (2, vec![2]));

    // 2 缩略图：有图的拼出两张图的颜色；锁着的和坏的没有，墙上画装箱单或者格式。
    let made = library.thumbnail(PACK).expect("拼图");
    let drawn = image::open(made).expect("读得出").to_rgb8();
    let share = |near: fn(&[u8; 3]) -> bool| {
        let count = drawn.pixels().filter(|dot| near(&dot.0)).count();
        count * 100 / (drawn.width() * drawn.height()) as usize
    };
    assert!(share(|[red, _, blue]| *red > 150 && *blue < 90) > 10);
    assert!(share(|[red, _, blue]| *blue > 150 && *red < 90) > 10);
    for path in [LOCKED, BROKEN] {
        assert!(library.thumbnail(path).is_none(), "{path}");
    }

    // 3 信息：放进来就有；锁着的只知道格式和有密码。
    for path in [PACK, FIRST] {
        let metadata = &listed[path].metadata;
        assert_eq!(metadata["archiveFormat"], "ZIP", "{path}");
        assert_eq!(metadata["entryCount"].as_u64(), Some(4), "{path}");
    }
    assert!(
        listed[PACK].metadata["contents"]
            .to_string()
            .contains("2 张图")
    );
    let locked = &listed[LOCKED].metadata;
    assert_eq!(locked["hasPassword"], true);
    assert!(!locked.contains_key("entryCount"));
    assert!(!listed[BROKEN].metadata.contains_key("archiveFormat"));

    // 4 视图和筛选：用 `library-archive` 清单里声明的那些。
    let declared = library_kind("library-archive");
    let scope = || EntryScope {
        repo_id: repo_id.clone(),
        condition: Condition::field("asset.kind", "is", vec!["archive"]),
        ..EntryScope::default()
    };
    let views = declared["views"].as_array().expect("声明的视图");
    let found = query.load_groups(GroupRequest {
        scope: scope(),
        group_by: names(&views[0]["groupBy"]),
        subtitle: names(&views[0]["subtitle"]),
        ..Default::default()
    });
    let groups = found.expect("格式视图").groups;
    for format in ["ZIP", "7z"] {
        assert!(
            groups.iter().any(|group| group.label == format),
            "{format}：{groups:?}"
        );
    }
    let facets = query
        .load_facets(FacetRequest {
            scope: scope(),
            fields: names(&declared["facets"]),
            limit: None,
        })
        .expect("筛选项");
    for key in ["archiveFormat", "contentKinds", "hasPassword"] {
        let facet = facets.facets.iter().find(|facet| facet.key == key);
        assert!(facet.is_some_and(|facet| !facet.values.is_empty()), "{key}");
    }

    // 5 预览：当文件夹翻，里面的文件用各自类型的预览，套着的接着开。
    let read = |path: &str| {
        let request = FileReadRequest {
            repo_id: repo_id.clone(),
            path: path.into(),
        };
        let bytes = query.read_file(request);
        String::from_utf8(bytes.unwrap_or_else(|error| panic!("{path}：{error}"))).expect("文字")
    };
    assert_eq!(
        inside(library, &format!("{PACK}//")),
        ["贴图", "套着.zip", "说明.txt"]
    );
    assert_eq!(
        inside(library, &format!("{PACK}//贴图")),
        ["红.png", "蓝.png"]
    );
    assert_eq!(read(&format!("{PACK}//说明.txt")), NOTE);
    assert_eq!(read(&format!("{PACK}//套着.zip//岸线.txt")), "岸线\n");
    assert_eq!(read(&format!("{FIRST}//说明.txt")), NOTE);
    let small = library.thumbnail(&format!("{PACK}//贴图/红.png"));
    assert!(small.is_some(), "包里的图也有缩略图");
    for path in [GAP, BROKEN] {
        let reason = browse(library, &format!("{path}//")).expect_err("打不开");
        assert!(!reason.is_empty(), "{path}");
    }
    // 有密码的：先问，错了再问，对了照常看。
    let top = format!("{LOCKED}//");
    let asked = browse(library, &top).expect("问密码").locked;
    assert!(asked.is_some_and(|lock| lock.names_hidden && !lock.wrong_password));
    let unlock = |password: &str| {
        let browser = &library.services.file_browser;
        browser
            .unlock_archive(ArchiveUnlockRequest {
                repo_id: repo_id.clone(),
                archive_path: LOCKED.into(),
                password: password.into(),
            })
            .expect("试密码")
    };
    assert!(unlock("不对").is_some_and(|lock| lock.wrong_password));
    assert_eq!(unlock(PASSWORD), None);
    assert_eq!(inside(library, &top), ["第一卷"]);
    assert!(read(&format!("{LOCKED}//第一卷/潮位.txt")).contains("1.8 米"));

    // 离开以后又要密码；文件夹能整个交给别的软件。
    let browser = &library.services.file_browser;
    browser.close_locked_archives().expect("离开");
    assert!(browse(library, &top).expect("再打开").locked.is_some());
    let folder = query.resolve_file_path(FileReadRequest {
        repo_id: repo_id.clone(),
        path: format!("{PACK}//贴图"),
    });
    assert!(folder.expect("取文件夹").join("蓝.png").is_file());

    // 取出来就是普通素材，记着来自哪个包；包本身不变。
    let taken = library
        .services
        .tasks
        .run::<EntryGather>(GatherRequest {
            repo_id: repo_id.clone(),
            parent_path: Some("取出来的".into()),
            method: GatherMethod::Archive,
            on_duplicate: Default::default(),
            items: vec![crate::shell::gather::item(GatherSource::Archive {
                path: PACK.into(),
                entries: vec!["贴图/红.png".into()],
            })],
        })
        .expect("取出来")
        .result;
    assert_eq!(taken.collected[0].path, "取出来的/红.png");
    assert!(taken.failed.is_empty());
    let out = library.entries("取出来的");
    let red = &out["取出来的/红.png"];
    assert_eq!(red.asset_kind.as_deref(), Some("image"));
    assert!(
        red.metadata["extractedFrom"]
            .to_string()
            .contains("素材.zip")
    );
    assert_eq!(inside(library, &format!("{PACK}//")).len(), 3);
    // 6 进度不适用。
}
