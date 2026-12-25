//! 混放验收里漫画的那一半：一套三卷，容器各不相同（CBZ、普通 ZIP、CBT），旁边有一个装着文档的压缩包。

use std::collections::BTreeMap;
use std::fs;
use std::io::{Cursor, Write};
use std::path::Path;

use super::{Library, library_kind, names};
use crate::backend::services::repository::{
    EntryScope, FacetRequest, FileBrowserEntry, FileReadRequest, GroupRequest,
    ProgressRecordRequest, SmartFolderFilter,
};

const FOLDER: &str = "漫画";
/// 一套里的几卷，按该有的次序。
const VOLUMES: [&str; 3] = [
    "[林屿] 潮汐邮局 第1卷 [晨光汉化组].cbz",
    "[林屿] 潮汐邮局 第2卷 [晨光汉化组].zip",
    "[林屿] 潮汐邮局 第3卷 [晨光汉化组].cbt",
];
const BACKUP: &str = "文档备份.zip";
/// 每一页的宽高和颜色；包里故意不按次序放，第 10 页该排在第 2 页后面。
const PAGES: [(&str, (u32, u32), [u8; 3]); 3] = [
    ("10.png", (120, 80), [40, 40, 220]),
    ("1.png", (60, 90), [220, 40, 40]),
    ("2.png", (60, 90), [40, 220, 40]),
];

fn volume(at: usize) -> String {
    format!("{FOLDER}/{}", VOLUMES[at])
}

/// 每卷三页，第一卷带着 `ComicInfo.xml`。
pub(super) fn write_samples(root: &Path) {
    let folder = root.join(FOLDER);
    fs::create_dir_all(&folder).expect("建文件夹");
    let mut pages = PAGES
        .iter()
        .map(|(name, (width, height), color)| {
            let mut png = Cursor::new(Vec::new());
            image::RgbImage::from_pixel(*width, *height, image::Rgb(*color))
                .write_to(&mut png, image::ImageFormat::Png)
                .expect("画一页");
            (*name, png.into_inner())
        })
        .collect::<Vec<_>>();
    fs::write(folder.join(VOLUMES[1]), zipped(&pages)).expect("写第二卷");
    fs::write(folder.join(VOLUMES[2]), tarred(&pages)).expect("写第三卷");
    let info = "<?xml version=\"1.0\" encoding=\"utf-8\"?><ComicInfo><Series>潮汐邮局</Series>\
        <Title>灯还亮着</Title><Publisher>海雾文库</Publisher><Manga>YesAndRightToLeft</Manga></ComicInfo>";
    pages.push(("ComicInfo.xml", info.as_bytes().to_vec()));
    fs::write(folder.join(VOLUMES[0]), zipped(&pages)).expect("写第一卷");
    let backup = [("说明.txt", b"notes".to_vec())];
    fs::write(folder.join(BACKUP), zipped(&backup)).expect("写备份");
}

pub(super) fn zipped(files: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in files {
        let options = zip::write::SimpleFileOptions::default();
        writer.start_file(*name, options).expect("放进压缩包");
        writer.write_all(bytes).expect("放进压缩包");
    }
    writer.finish().expect("收尾").into_inner()
}

/// ustar：512 字节一个头，内容补齐到 512。
fn tarred(files: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut tar = Vec::new();
    for (name, bytes) in files {
        let mut head = [0_u8; 512];
        head[..name.len()].copy_from_slice(name.as_bytes());
        head[100..108].copy_from_slice(b"0000644\0");
        head[108..116].copy_from_slice(b"0000000\0");
        head[116..124].copy_from_slice(b"0000000\0");
        head[124..136].copy_from_slice(format!("{:011o}\0", bytes.len()).as_bytes());
        head[136..148].copy_from_slice(b"00000000000\0");
        head[148..156].copy_from_slice(b"        ");
        head[156] = b'0';
        head[257..265].copy_from_slice(b"ustar\x0000");
        let sum: u32 = head.iter().map(|byte| u32::from(*byte)).sum();
        head[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
        tar.extend_from_slice(&head);
        tar.extend_from_slice(bytes);
        tar.resize(tar.len().next_multiple_of(512), 0);
    }
    tar.resize(tar.len() + 1024, 0);
    tar
}

/// 逐条走一遍。
pub(super) fn check(library: &Library) {
    let query = &library.services.repository_query;
    let repo_id = library.repo_id.clone();
    let listed: BTreeMap<String, FileBrowserEntry> = library.entries(FOLDER);
    let volumes = [volume(0), volume(1), volume(2)];

    // 1 识别：三种容器都算漫画、成一套，装文档的压缩包不算。
    for path in &volumes {
        assert_eq!(listed[path].asset_kind.as_deref(), Some("manga"), "{path}");
    }
    let backup = format!("{FOLDER}/{BACKUP}");
    assert_ne!(listed[&backup].asset_kind.as_deref(), Some("manga"));
    let id = |path: &str| listed[path].asset_id.clone().expect("素材编号");
    let set = query.list_group_members(repo_id.clone(), id(&volumes[1]));
    let set = set.expect("读一组").expect("成一套");
    assert_eq!(set.group.title, "潮汐邮局");
    assert_eq!(set.group.subtitle.as_deref(), Some("林屿"));
    let ordered: Vec<_> = set
        .members
        .iter()
        .map(|one| (one.path.as_str(), one.number, one.unit.as_deref()))
        .collect();
    let wanted: Vec<_> = volumes
        .iter()
        .zip(1..)
        .map(|(path, number)| (path.as_str(), Some(number), Some("卷")))
        .collect();
    assert_eq!(ordered, wanted);

    // 2 缩略图：第一页是红的，不是包里先放的蓝的。
    for path in &volumes {
        let made = library.thumbnail(path);
        let made = made.unwrap_or_else(|| panic!("{path} 没有缩略图"));
        let cover = image::open(made).expect("读得出").to_rgb8();
        let dot = cover.get_pixel(cover.width() / 2, cover.height() / 2);
        assert!(dot[0] > 150 && dot[2] < 100, "{path} {dot:?}");
    }

    // 3 信息：放进来就有；名字和 `ComicInfo.xml` 各填各的。
    for (at, path) in volumes.iter().enumerate() {
        let metadata = &listed[path].metadata;
        assert_eq!(metadata["title"], "潮汐邮局", "{path}");
        assert_eq!(metadata["author"], "林屿", "{path}");
        assert_eq!(metadata["scanlationGroup"], "晨光汉化组", "{path}");
        assert_eq!(metadata["volumeNumber"].as_u64(), Some(at as u64 + 1));
        assert_eq!(metadata["pageCount"].as_u64(), Some(3), "{path}");
    }
    assert_eq!(listed[&volumes[0]].metadata["publisher"], "海雾文库");
    assert_eq!(listed[&volumes[0]].metadata["readingDirection"], "rtl");

    // 4 视图：用 `library-manga` 清单里声明的那些。
    let declared = library_kind("library-manga");
    let scope = || EntryScope {
        repo_id: repo_id.clone(),
        filter: SmartFolderFilter {
            asset_kinds: Some(vec!["manga".into()]),
            ..Default::default()
        },
        extensions: None,
    };
    for (id, label) in [("series", "潮汐邮局"), ("authors", "林屿")] {
        let views = declared["views"].as_array().expect("声明的视图");
        let view = views.iter().find(|view| view["id"] == id).expect("视图");
        let found = query.load_groups(GroupRequest {
            scope: scope(),
            group_by: names(&view["groupBy"]),
            subtitle: names(&view["subtitle"]),
            ..Default::default()
        });
        let groups = found.expect("分组视图").groups;
        let labels: Vec<_> = groups.iter().map(|group| group.label.as_str()).collect();
        assert_eq!(labels, [label], "{id}");
    }

    // 5 预览：列出三页，次序照数字；取一页小的，宽高写原来的；没有的页不在结果里。
    for path in &volumes {
        let file = || FileReadRequest {
            repo_id: repo_id.clone(),
            path: path.clone(),
        };
        let pages = query.list_book_pages(file(), false).expect("列页");
        assert_eq!(pages.pages.len(), 3, "{path}");
        let taken = query.read_book_pages(file(), &[0, 2, 7], 40, false);
        let colors: Vec<_> = taken
            .iter()
            .filter_map(|(index, page)| Some((*index, page.as_ref().ok()?)))
            .map(|(index, page)| {
                let dot = *page.image.to_rgb8().get_pixel(5, 5);
                (index, (page.width, page.height), dot[0] > dot[2])
            })
            .collect();
        let wanted = [(0, (60, 90), true), (2, (120, 80), false)];
        assert_eq!(colors, wanted, "{path}");
    }
    let broken = query.list_book_pages(
        FileReadRequest {
            repo_id: repo_id.clone(),
            path: backup,
        },
        false,
    );
    assert!(broken.is_err() || broken.is_ok_and(|pages| pages.pages.is_empty()));

    // 6 进度：看到第 2 页进「继续」，带着第几页；读完就不在了。
    let mut progress = ProgressRecordRequest {
        repo_id: repo_id.clone(),
        asset_id: id(&volumes[0]),
        percent: 66.0,
        position_ms: None,
        duration_ms: None,
        position_label: Some("第 2 页".into()),
        finished: false,
    };
    let reading = || {
        let list = query.list_continue_entries(repo_id.clone());
        let list = list.expect("「继续」列表").into_iter();
        let mine = list.filter(|item| item.entry.path == volumes[0]);
        mine.map(|item| item.progress.position_label.unwrap_or_default())
            .collect::<Vec<_>>()
    };
    query.record_progress(progress.clone()).expect("记进度");
    assert_eq!(reading(), ["第 2 页"]);
    let facets = query
        .load_facets(FacetRequest {
            scope: scope(),
            fields: names(&declared["facets"]),
            limit: None,
        })
        .expect("筛选项");
    let filled: Vec<_> = facets
        .facets
        .iter()
        .filter(|facet| !facet.values.is_empty())
        .map(|facet| facet.key.as_str())
        .collect();
    assert_eq!(filled, ["author", "publisher", "progressStatus"]);
    progress.finished = true;
    progress.percent = 100.0;
    query.record_progress(progress).expect("记读完");
    assert!(reading().is_empty(), "读完了还在「继续」里");
}
