//! 混放验收里游戏、软件和项目的那一半：各占一个文件夹的一个游戏和一个项目，两个版本的安装包，还有一个坏的。

use std::fs;
use std::path::Path;

use super::{FIXTURES, Library, library_kind, names};
use crate::backend::services::repository::{
    EntryScope, FacetRequest, FileReadRequest, GroupRequest, SmartFolderFilter,
};

const FOLDER: &str = "作品";
const GAME: &str = "作品/夜航灯塔 v1.2/NightKeeper.exe";
const PROJECT: &str = "作品/tide-clock/Cargo.toml";
const SETUPS: [&str; 2] = [
    "作品/tide-recorder_1.1.0_amd64.deb",
    "作品/tide-recorder_1.2.0_amd64.deb",
];
const BROKEN: &str = "作品/坏的.deb";
const README: &str = "# 潮汐时钟\n\n桌面上的一只钟，指针跟着潮水走。\n\n```sh\ncargo run\n```\n";

/// 只有文件头的 64 位 Windows 程序。
fn program() -> Vec<u8> {
    let mut bytes = vec![0; 0x400];
    bytes[..2].copy_from_slice(b"MZ");
    bytes[0x3c] = 0x80;
    bytes[0x80..0x84].copy_from_slice(b"PE\0\0");
    bytes[0x84..0x86].copy_from_slice(&0x8664u16.to_le_bytes());
    // 可选头的大小、属性，接着是 PE32+ 的可选头，子系统写窗口程序。
    bytes[0x94..0x96].copy_from_slice(&240u16.to_le_bytes());
    bytes[0x96..0x98].copy_from_slice(&0x22u16.to_le_bytes());
    bytes[0x98..0x9a].copy_from_slice(&0x20bu16.to_le_bytes());
    bytes[0xdc..0xde].copy_from_slice(&2u16.to_le_bytes());
    bytes[0x104..0x108].copy_from_slice(&16u32.to_le_bytes());
    bytes
}

fn picture(color: [u8; 3]) -> image::RgbImage {
    image::RgbImage::from_pixel(640, 360, image::Rgb(color))
}

pub(super) fn write_samples(root: &Path) {
    let write = |path: &str, bytes: &[u8]| {
        let path = root.join(path);
        fs::create_dir_all(path.parent().expect("文件夹")).expect("建文件夹");
        fs::write(path, bytes).expect("写文件");
    };
    write(GAME, &program());
    let game = "作品/夜航灯塔 v1.2";
    write(&format!("{game}/UnityPlayer.dll"), b"x");
    write(
        &format!("{game}/NightKeeper_Data/app.info"),
        "檐角工房\n夜航灯塔".as_bytes(),
    );
    write(&format!("{game}/NightKeeper_Data/globalgamemanagers"), b"x");
    write(
        &format!("{game}/说明.txt"),
        "你是岛上最后一个守灯人。\n".as_bytes(),
    );
    fs::create_dir_all(root.join(game).join("截图")).expect("建文件夹");
    for (name, color) in [
        ("cover.png", [30, 40, 90]),
        ("截图/01.png", [40, 90, 60]),
        ("截图/02.png", [120, 40, 60]),
    ] {
        let path = root.join(game).join(name);
        picture(color).save(path).expect("画图");
    }
    write(
        PROJECT,
        b"[package]\nname = \"tide-clock\"\nversion = \"0.3.0\"\nlicense = \"MIT\"\ndescription = \"tide on the desktop\"\n",
    );
    write("作品/tide-clock/README.md", README.as_bytes());
    write(
        "作品/tide-clock/src/main.rs",
        "fn main() {}\n".repeat(80).as_bytes(),
    );
    write(
        "作品/tide-clock/ui/style.css",
        "a { color: red }\n".repeat(12).as_bytes(),
    );
    for path in SETUPS {
        let name = path.rsplit('/').next().expect("文件名");
        fs::copy(format!("{FIXTURES}/{name}"), root.join(path)).expect("放安装包");
    }
    write(BROKEN, b"!<arch>\nbroken");
}

pub(super) fn check(library: &Library) {
    let Library { repo_id, .. } = library;
    let query = &library.services.repository_query;

    // 1 识别：整个文件夹当一件，里面的图和文件不散在外面。
    let listed = library.entries(FOLDER);
    let kinds = [
        (GAME, "game"),
        (PROJECT, "project"),
        (SETUPS[0], "software"),
        (SETUPS[1], "software"),
    ];
    for (path, kind) in kinds {
        let entry = listed
            .get(path)
            .unwrap_or_else(|| panic!("{path} 不在 {:?}", listed.keys().collect::<Vec<_>>()));
        assert_eq!(entry.asset_kind.as_deref(), Some(kind), "{path}");
    }
    assert_eq!(listed.len(), 5, "{:?}", listed.keys().collect::<Vec<_>>());
    let whole = |path: &str| listed[path].work_folder.clone().expect("占一个文件夹");
    assert_eq!(whole(GAME).path, "作品/夜航灯塔 v1.2");
    assert_eq!(whole(GAME).file_count, 8);
    assert_eq!(listed[PROJECT].name, "tide-clock");
    let group = listed[SETUPS[0]].asset_group.as_ref().expect("成一组");
    assert_eq!(group.count, 2);

    // 2 缩略图：游戏用封面，软件用图标；坏的和项目没有。
    let shown = |path: &str| {
        let made = library.thumbnail(path);
        let made = made.unwrap_or_else(|| panic!("{path} 没有缩略图"));
        image::open(made).expect("读得出").to_rgb8()
    };
    let cover = shown(GAME);
    let middle = cover.get_pixel(cover.width() / 2, cover.height() / 2);
    assert!(middle.0[2] > middle.0[0] && middle.0[2] > 60, "{middle:?}");
    shown(SETUPS[0]);
    for path in [PROJECT, BROKEN] {
        assert!(library.thumbnail(path).is_none(), "{path}");
    }

    // 3 信息：放进来就有。
    let game = &listed[GAME].metadata;
    assert_eq!(game["title"], "夜航灯塔");
    assert_eq!(game["developer"], "檐角工房");
    assert_eq!(game["engine"], "Unity");
    assert_eq!(game["version"], "1.2");
    let project = &listed[PROJECT].metadata;
    assert_eq!(project["language"], "Rust");
    assert_eq!(project["license"], "MIT");
    assert_eq!(listed[SETUPS[1]].metadata["version"], "1.2.0");
    assert!(!listed[BROKEN].metadata.contains_key("version"));

    // 4 视图和筛选：用各自清单里声明的那些。
    for (plugin, kind, label, facet) in [
        ("library-game", "game", "Windows", "engine"),
        ("library-project", "project", "Rust", "license"),
        ("library-software", "software", "Tidal Studio", "platform"),
    ] {
        let declared = library_kind(plugin);
        let scope = || EntryScope {
            repo_id: repo_id.clone(),
            filter: SmartFolderFilter {
                asset_kinds: Some(vec![kind.into()]),
                ..Default::default()
            },
            extensions: None,
        };
        let views = declared["views"].as_array().expect("声明的视图");
        let found = query.load_groups(GroupRequest {
            scope: scope(),
            group_by: names(&views[0]["groupBy"]),
            subtitle: names(&views[0]["subtitle"]),
            ..Default::default()
        });
        let groups = found.expect("视图").groups;
        assert!(
            groups.iter().any(|group| group.label == label),
            "{label}：{groups:?}"
        );
        let fields = names(&declared["facets"]);
        assert!(fields.iter().any(|key| key == facet), "{fields:?}");
        let facets = query.load_facets(FacetRequest {
            scope: scope(),
            fields,
            limit: None,
        });
        let facets = facets.expect("筛选项").facets;
        let facet = facets.iter().find(|one| one.key == facet);
        assert!(facet.is_some_and(|facet| !facet.values.is_empty()));
    }

    // 5 预览：截图、说明和用哪个文件启动；坏的说明原因或什么都没有，不出错在别处。
    let request = |path: &str| FileReadRequest {
        repo_id: repo_id.clone(),
        path: path.into(),
    };
    let open = |path: &str| {
        let opened = query.open_work(request(path), false);
        opened
            .unwrap_or_else(|error| panic!("{path}：{error}"))
            .info
    };
    let game = open(GAME);
    assert_eq!(game.launch[0].path, GAME);
    assert!(
        game.pictures
            .iter()
            .any(|path| path.ends_with("截图/01.png"))
    );
    let words = game.readme.expect("说明").path;
    let bytes = query.read_file(request(&words)).expect("读得到说明");
    assert!(String::from_utf8_lossy(&bytes).contains("守灯人"));
    let project = open(PROJECT);
    assert_eq!(project.languages[0].name, "Rust");
    assert!(
        project
            .readme
            .is_some_and(|text| text.path.ends_with("README.md"))
    );
    // 6 进度不适用。
}
