//! 游戏文件夹：按各引擎自己的特征文件认，认出引擎的同时定下主文件。

use std::path::Path;

use super::look::{extension, join, stem, Listing, Look};
use super::programs;
use super::web::Page;
use super::{Found, Kind};
use crate::source::Source;

/// 名字以数字结尾的分卷，BGI 用这种。
const BGI_PACKS: [&str; 5] = ["data01", "data02", "sysgrp", "sysprg", "system.arc"];
/// Steam、GOG、Epic 带来的文件：有它又有程序，多半是游戏。
const STORE_FILES: [&str; 11] = [
    "steam_api.dll",
    "steam_api64.dll",
    "libsteam_api.so",
    "steam_appid.txt",
    "steam_emu.ini",
    "cream_api.ini",
    "eossdk-win64-shipping.dll",
    "eossdk-win32-shipping.dll",
    "galaxy.dll",
    "galaxy64.dll",
    "onlinefix.ini",
];
/// 主程序不在最外面时常见的地方。
const PROGRAM_FOLDERS: [&str; 8] = [
    "bin",
    "bin/x64",
    "bin/win64",
    "bin/win32",
    "binaries/win64",
    "x64",
    "win64",
    "release",
];

struct Folder<'a> {
    look: &'a Look,
    list: &'a Listing,
    /// 能启动的，Windows 的在前。
    programs: Vec<String>,
}

/// 认出来是哪个引擎，和主程序是哪个（空着就按像不像挑）。
type Hit = (&'static str, Option<String>);

impl Folder<'_> {
    fn has(&self, name: &str) -> bool {
        self.list.file(name).is_some()
    }

    fn inside(&self, path: &str) -> bool {
        self.look.file(path).is_some()
    }

    fn any(&self, wanted: &str) -> bool {
        self.list.with(wanted).next().is_some()
    }

    /// 和 `stem` 同名的程序。
    fn program(&self, wanted: &str) -> Option<String> {
        let mut found = self.programs.iter();
        found
            .find(|name| stem(name).eq_ignore_ascii_case(wanted))
            .cloned()
    }
}

pub fn detect(look: &Look, list: &Listing, project: bool) -> Option<Found> {
    let mut programs = programs::windows(list);
    programs.extend(programs::linux(list));
    let folder = Folder {
        look,
        list,
        programs,
    };
    let engine = maker(&folder)
        .or_else(|| unity(&folder))
        .or_else(|| big_engine(&folder))
        .or_else(|| visual_novel(&folder))
        .or_else(|| small_engine(&folder));
    if let Some((engine, main)) = engine {
        let lead = main.or_else(|| {
            programs::ranked(look, "", &folder.programs)
                .into_iter()
                .next()
        });
        return Some(Found::new(
            Kind::Game,
            lead.or_else(|| without_program(&folder))?,
            Some(engine),
        ));
    }
    if project {
        return None;
    }
    let lead = store(&folder)?;
    Some(Found::new(Kind::Game, lead, None))
}

/// 没有程序的游戏（只有网页的、只有数据的）用最能代表它的文件。
fn without_program(folder: &Folder) -> Option<String> {
    let known = ["index.html", "www/index.html", "RPG_RT.ldb", "data.win"];
    let known = known.iter().find_map(|name| folder.look.file(name));
    known.or_else(|| {
        let script = folder
            .list
            .files
            .iter()
            .find(|name| ["sh", "py"].contains(&extension(name).as_str()));
        script.cloned()
    })
}

fn maker(folder: &Folder) -> Option<Hit> {
    let main = || folder.program("game").or_else(|| folder.program("nw"));
    if folder.has("RPG_RT.ldb") {
        return Some(("RPG Maker 2000/2003", folder.program("RPG_RT")));
    }
    for (wanted, library, engine) in [
        ("rgssad", "RGSS1", "RPG Maker XP"),
        ("rgss2a", "RGSS2", "RPG Maker VX"),
        ("rgss3a", "RGSS3", "RPG Maker VX Ace"),
    ] {
        let named = || {
            folder.has("Game.ini")
                && folder
                    .look
                    .text("Game.ini")
                    .is_some_and(|text| text.contains(library))
        };
        if !folder.programs.is_empty() && (folder.any(wanted) || named()) {
            return Some((engine, main()));
        }
    }
    let page = Page::find(folder.look)?;
    let engine = page.engine(folder.look)?;
    Some((engine, main()))
}

fn unity(folder: &Folder) -> Option<Hit> {
    let look = folder.look;
    let mut found = folder.list.folders.iter().filter_map(|name| {
        let program = folder.program(
            name.strip_suffix("_Data")
                .or_else(|| name.strip_suffix("_data"))?,
        )?;
        let inside = look.list(name)?;
        let files = ["globalgamemanagers", "mainData", "data.unity3d", "app.info"];
        let folders = ["Managed", "il2cpp_data"];
        let ours = files.iter().any(|name| inside.file(name).is_some())
            || folders.iter().any(|name| inside.folder(name).is_some());
        ours.then_some(program)
    });
    let main = found.next()?;
    // 几个游戏的东西摊在一起，说不清是哪一个。
    found.next().is_none().then_some(("Unity", Some(main)))
}

fn big_engine(folder: &Folder) -> Option<Hit> {
    let (look, list) = (folder.look, folder.list);
    if folder.programs.is_empty() {
        return None;
    }
    if list.folder("Engine").is_some() && look.folder("Engine/Binaries").is_some() {
        let mut names = list.folders.iter().filter(|name| *name != "Engine");
        let name = names.find(|name| {
            [
                "Content/Paks",
                "Binaries/Win64",
                "Binaries/Win32",
                "Binaries/Linux",
            ]
            .iter()
            .any(|inner| look.folder(&join(name, inner)).is_some())
        });
        if let Some(name) = name {
            return Some(("Unreal Engine", folder.program(name)));
        }
    }
    let godot = list.with("pck").find_map(|pack| {
        let program = folder.program(stem(pack))?;
        starts_with(&look.opened(pack), b"GDPC").then_some(program)
    });
    if let Some(program) = godot {
        return Some(("Godot", Some(program)));
    }
    // 数据也可以直接接在程序后面，末尾四个字节是记号。
    let few = folder.programs.iter().take(3);
    let packed = few.filter(|name| ends_with(&look.opened(name), b"GDPC"));
    if let Some(program) = packed.into_iter().next() {
        return Some(("Godot", Some(program.clone())));
    }
    if folder.has("data.win") || folder.has("game.unx") {
        return Some(("GameMaker", None));
    }
    let source = list.folder("bin").is_some()
        && list
            .folders
            .iter()
            .take(40)
            .any(|name| folder.inside(&join(name, "gameinfo.txt")));
    source.then(|| ("Source", folder.program("hl2")))
}

fn visual_novel(folder: &Folder) -> Option<Hit> {
    let list = folder.list;
    if list.folder("renpy").is_some() && list.folder("game").is_some() {
        return Some(("Ren'Py", None));
    }
    if folder.programs.is_empty() {
        return None;
    }
    let names = || list.files.iter().map(|name| name.to_lowercase());
    let siglus = folder
        .programs
        .iter()
        .find(|name| name.to_lowercase().starts_with("siglusengine"));
    if siglus.is_some() || (folder.has("Scene.pck") && folder.has("Gameexe.dat")) {
        return Some(("SiglusEngine", siglus.cloned()));
    }
    if list.folder("REALLIVEDATA").is_some()
        || (folder.has("Seen.txt") && folder.has("Gameexe.ini"))
    {
        return Some(("RealLive", folder.program("RealLive")));
    }
    if folder.has("nscript.dat") || folder.has("arc.nsa") {
        return Some((
            "NScripter",
            folder
                .program("nscr")
                .or_else(|| folder.program("onscripter")),
        ));
    }
    if folder.has("cs2.exe") || (folder.has("scene.int") && folder.has("config.int")) {
        return Some(("CatSystem2", folder.program("cs2")));
    }
    if folder.has("ysbin.ypf") || folder.inside("pac/ysbin.ypf") {
        return Some(("YU-RIS", None));
    }
    if folder.has("root.pfs") {
        return Some(("Artemis", None));
    }
    if folder.inside("GameData/data0.pack") {
        return Some(("QLIE", None));
    }
    if folder.any("xp3") || folder.inside("data/startup.tjs") {
        return Some(("KiriKiri", None));
    }
    let packs = names().filter(|name| {
        name.ends_with(".arc") && BGI_PACKS.iter().any(|start| name.starts_with(start))
    });
    if folder.has("BGI.exe") || folder.has("BGI.gdb") || packs.count() >= 2 {
        return Some(("BGI", folder.program("BGI")));
    }
    let tyrano = list.folder("tyrano").is_some() && folder.inside("data/scenario/first.ks");
    tyrano.then_some(("TyranoBuilder", None))
}

fn small_engine(folder: &Folder) -> Option<Hit> {
    let list = folder.list;
    if folder.programs.is_empty() {
        return None;
    }
    let wolf = [
        "Data.wolf",
        "Data/BasicData.wolf",
        "Data/BasicData/Game.dat",
    ];
    let signs: [(bool, &str); 7] = [
        (
            wolf.iter().any(|name| folder.inside(name)),
            "WOLF RPG Editor",
        ),
        (
            folder.has("data.dts") && folder.has("runtime.rts"),
            "SRPG Studio",
        ),
        (
            folder.has("bakinplayer.exe") || folder.inside("data/data.rbpack"),
            "RPG Developer Bakin",
        ),
        (folder.has("love.dll"), "LÖVE"),
        (folder.has("acsetup.cfg"), "Adventure Game Studio"),
        (folder.has("libcocos2d.dll"), "Cocos2d-x"),
        (
            list.folder("Content").is_some()
                && (folder.has("MonoGame.Framework.dll") || folder.has("FNA.dll")),
            "MonoGame",
        ),
    ];
    let found = signs.iter().find(|(found, _)| *found);
    found.map(|(_, engine)| (*engine, None))
}

/// 引擎认不出，但带着商店的文件：要有程序才算。
fn store(folder: &Folder) -> Option<String> {
    let sign = |list: &Listing| {
        STORE_FILES.iter().any(|name| list.file(name).is_some())
            || list
                .files
                .iter()
                .any(|name| name.starts_with("goggame-") && name.ends_with(".info"))
    };
    let mut signed = sign(folder.list);
    let mut deep = None;
    for name in PROGRAM_FOLDERS {
        let Some((name, list)) = folder.look.folder(name).and_then(|name| {
            let list = folder.look.list(&name)?;
            Some((name, list))
        }) else {
            continue;
        };
        signed |= sign(&list);
        let programs = programs::windows(&list);
        if deep.is_none() && !programs.is_empty() {
            deep = programs::ranked(folder.look, &name, &programs)
                .into_iter()
                .next();
        }
    }
    if !signed {
        return None;
    }
    let near = programs::ranked(folder.look, "", &folder.programs)
        .into_iter()
        .next();
    near.or(deep)
}

fn starts_with(path: &Path, magic: &[u8]) -> bool {
    let read = Source::open(path).and_then(|source| source.read_some(0, magic.len()));
    read.is_ok_and(|bytes| bytes == magic)
}

fn ends_with(path: &Path, magic: &[u8]) -> bool {
    let read = Source::open(path).and_then(|source| {
        source.read_some(source.len().saturating_sub(magic.len() as u64), magic.len())
    });
    read.is_ok_and(|bytes| bytes == magic)
}
