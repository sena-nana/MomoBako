//! 便携软件的文件夹：一个主程序加它自己的库和数据。
//!
//! 宁可漏认：漏了的文件夹还是普通文件夹，错认会把不相干的东西藏起来。放着好几个不相干程序的工具箱、装着
//! 安装包的下载文件夹、主要是图片视频文档的文件夹都不算。

use std::path::Path;

use super::look::{extension, join, stem, Listing, Look};
use super::programs::{minor, never, ranked, related, windows};
use crate::facts::{Facts, PORTABLE};
use crate::formats::pe::{self, Pe};
use crate::formats::pe_version::Info;
use crate::formats::{installer, SOFTWARE};
use crate::naming::{key, read_folder_name};

/// 程序比这还多的多半是工具箱，也不值得逐个打开。
const MAX_PROGRAMS: usize = 40;
const MAX_FILES: usize = 5_000;
const MAX_DEPTH: usize = 6;
/// 散在最外面的图片、视频、文档到这么多就不算一件软件。
const LOOSE: usize = 5;

/// 用户自己的东西常见的格式。软件自带的界面图多是 PNG、SVG 和 ICO，不算进来。
const MEDIA: [&str; 24] = [
    "jpg", "jpeg", "heic", "raw", "cr2", "nef", "mp4", "mkv", "avi", "mov", "wmv", "flv", "mp3",
    "flac", "m4a", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "pdf", "epub", "psd",
];
const PICTURES: [&str; 5] = ["png", "gif", "bmp", "webp", "avif"];
const ARCHIVES: [&str; 8] = ["zip", "rar", "7z", "tar", "gz", "xz", "zst", "iso"];
/// 大软件常顺带放着的命令行工具，产品名和主程序对不上也不算不相干。
const TOOLS: [&str; 20] = [
    "7z", "7za", "7zr", "aria2c", "curl", "wget", "ffmpeg", "ffprobe", "ffplay", "adb", "fastboot",
    "yt-dlp", "node", "python", "pythonw", "java", "javaw", "sqlite3", "busybox", "rg",
];
/// 装着部件的文件夹，里面有程序也是主程序的一部分。
const PARTS: [&str; 19] = [
    "modules",
    "bin",
    "lib",
    "libs",
    "plugins",
    "plugin",
    "resources",
    "tools",
    "jre",
    "jdk",
    "runtime",
    "runtimes",
    "x64",
    "x86",
    "win32",
    "win64",
    "app",
    "_internal",
    "locales",
];

struct Program {
    name: String,
    /// 有窗口，不是命令行工具。
    gui: bool,
    info: Info,
}

pub fn detect(look: &Look, list: &Listing) -> Option<String> {
    // 别的软件的部件不单独算一件。
    let own = look.name().to_lowercase();
    if PARTS.contains(&own.as_str()) || own == "updater" || own == "update" {
        return None;
    }
    let names = windows(list);
    if names.is_empty() || names.len() > MAX_PROGRAMS {
        return None;
    }
    // PortableApps 的启动器自己就是用 NSIS 做的，有它的说明文件就不用再看别的。
    if look.file("App/AppInfo/appinfo.ini").is_some() {
        return ranked(look, "", &names).into_iter().next();
    }
    let packages = |name: &&String| {
        let extension = extension(name);
        extension != "exe" && SOFTWARE.contains(&extension.as_str())
    };
    let archives = list
        .files
        .iter()
        .filter(|name| ARCHIVES.contains(&extension(name).as_str()));
    if list.files.iter().any(|name| packages(&name)) || archives.count() >= 2 {
        return None;
    }
    let programs = opened(look, &names)?;
    let ranked = ranked(look, "", &names);
    let main = main_program(look, &programs, &ranked)?;
    if !is_toolbox(look, &programs, main)
        && has_own_files(look, list, &programs, main)
        && !is_media(look, list, main)
        && !holds_others(look, list, main)
    {
        return Some(main.name.clone());
    }
    None
}

/// 逐个打开程序。有一个是安装程序，这里就是放安装包的地方。打不开的当数据文件。
fn opened(look: &Look, names: &[String]) -> Option<Vec<Program>> {
    let mut programs = Vec::new();
    for name in names {
        let pe = match Pe::open(&look.opened(name)) {
            Ok(pe) => pe,
            Err(error) => {
                eprintln!("program skipped {name}: {error}");
                continue;
            }
        };
        let info = pe.version_info();
        if installer::kind(&pe, &info, stem(name)).is_some() {
            return None;
        }
        programs.push(Program {
            name: name.clone(),
            gui: pe.gui,
            info,
        });
    }
    Some(programs)
}

/// 排在最前面的能打开的程序；产品名和文件夹名对得上的优先。
fn main_program<'a>(
    look: &Look,
    programs: &'a [Program],
    ranked: &[String],
) -> Option<&'a Program> {
    let title = read_folder_name(&look.name()).title;
    let mut sorted: Vec<&Program> = ranked
        .iter()
        .filter_map(|name| programs.iter().find(|program| program.name == *name))
        .collect();
    let product = |program: &Program| {
        pe::product_name(&program.info).is_some_and(|name| related(&name, &title))
    };
    let named = |program: &Program| {
        let own = key(stem(&program.name));
        own == key(&title) || pe::product_name(&program.info).is_some_and(|name| own == key(&name))
    };
    // 稳定排序：同样像的保持原来的先后。
    sorted.sort_by_key(|program| {
        let close = related(stem(&program.name), &title) || product(program);
        (minor(&program.name), !named(program), !program.gui, !close)
    });
    sorted.into_iter().next()
}

/// 有没有和主程序不相干的程序。
fn is_toolbox(look: &Look, programs: &[Program], main: &Program) -> bool {
    let product = pe::product_name(&main.info).map(|name| key(&name));
    let title = read_folder_name(&look.name()).title;
    let matched = related(stem(&main.name), &title)
        || product
            .as_ref()
            .is_some_and(|product| related(product, &title));
    let mut unknown = 0;
    for program in programs.iter().filter(|program| program.name != main.name) {
        let own = pe::product_name(&program.info).map(|name| key(&name));
        let name = stem(&program.name);
        let same = own.is_some() && own == product;
        if same
            || related(name, stem(&main.name))
            || (matched && TOOLS.contains(&name.to_lowercase().as_str()))
        {
            continue;
        }
        if minor(name) && (own.is_none() || pe::vendor(&program.info) == pe::vendor(&main.info)) {
            continue;
        }
        match (&own, &product) {
            (Some(own), Some(product)) if !related(own, product) => return true,
            _ => unknown += 1,
        }
    }
    // 没写产品名的说不清，主程序和文件夹对得上时容许有几个。
    unknown > if matched { 3 } else { 0 }
}

/// 有自己的库或数据。只有一个程序和几份说明的，要和文件夹同名才算。
fn has_own_files(look: &Look, list: &Listing, programs: &[Program], main: &Program) -> bool {
    let main = stem(&main.name);
    let library = list.with("dll").next().is_some();
    let data = list.files.iter().any(|name| {
        let whole = stem(name).to_lowercase();
        let own = whole == main.to_lowercase() || whole == format!("{}.exe", main.to_lowercase());
        own && ![
            "exe", "txt", "md", "pdf", "jpg", "png", "url", "lnk", "torrent",
        ]
        .contains(&extension(name).as_str())
    });
    let inner = || {
        let parts = list
            .folders
            .iter()
            .filter(|name| PARTS.contains(&name.to_lowercase().as_str()));
        parts.into_iter().any(|name| holds_library(look, name, 0))
    };
    if library || data || inner() {
        return true;
    }
    let papers = [
        "txt", "md", "html", "htm", "pdf", "chm", "url", "ini", "json", "xml", "cfg", "dat", "log",
    ];
    let only = list.files.iter().all(|name| {
        extension(name) == "exe"
            || papers.contains(&extension(name).as_str())
            || !name.contains('.')
    });
    let title = read_folder_name(&look.name()).title;
    let mains = programs
        .iter()
        .filter(|program| !minor(&program.name))
        .count();
    mains <= 1 && list.folders.is_empty() && only && related(main, &title)
}

/// 这个文件夹里有没有库；插件常常各有一个文件夹，往下看三层。
fn holds_library(look: &Look, folder: &str, depth: usize) -> bool {
    let Some(list) = look.list(folder) else {
        return false;
    };
    let own = ["dll", "asar"]
        .iter()
        .any(|kind| list.with(kind).next().is_some());
    own || (depth < 3
        && list
            .folders
            .iter()
            .take(40)
            .any(|name| holds_library(look, &join(folder, name), depth + 1)))
}

/// 图片、音视频和文档。
pub fn is_media_kind(kind: &str) -> bool {
    MEDIA.contains(&kind) || PICTURES.contains(&kind)
}

/// 里面主要是用户自己的图片、视频和文档。
fn is_media(look: &Look, list: &Listing, main: &Program) -> bool {
    let known = |name: &str| {
        let name = stem(name).to_lowercase();
        let words = [
            "readme",
            "license",
            "manual",
            "help",
            "changelog",
            "guide",
            "说明",
            "手册",
            "教程",
            "帮助",
            "截图",
            "screenshot",
            "cover",
            "logo",
            "icon",
        ];
        words.iter().any(|word| name.contains(word)) || related(&name, stem(&main.name))
    };
    let kind = |name: &str| extension(name);
    let loose = list.files.iter().filter(|name| {
        let kind = kind(name);
        (MEDIA.contains(&kind.as_str()) || PICTURES.contains(&kind.as_str())) && !known(name)
    });
    if loose.count() >= LOOSE {
        return true;
    }
    let (mut media, mut all) = (0usize, 0usize);
    walk(look, "", 0, &mut |name| {
        all += 1;
        media += usize::from(MEDIA.contains(&kind(name).as_str()));
        all < MAX_FILES
    });
    media >= 10 && media * 2 > all
}

/// 逐层看文件名，`each` 说不用再看时停。
fn walk(look: &Look, folder: &str, depth: usize, each: &mut impl FnMut(&str) -> bool) -> bool {
    let Some(list) = look.list(folder) else {
        return true;
    };
    if !list.files.iter().all(|name| each(name)) {
        return false;
    }
    depth >= MAX_DEPTH
        || list
            .folders
            .iter()
            .all(|name| walk(look, &join(folder, name), depth + 1, each))
}

/// 里面还有别的软件、游戏或项目：两个以上各自带着程序和库的文件夹，或者一个游戏。
fn holds_others(look: &Look, list: &Listing, main: &Program) -> bool {
    let folders = list
        .folders
        .iter()
        .filter(|name| !PARTS.contains(&name.to_lowercase().as_str()) && !name.starts_with('.'));
    let mut others = 0;
    for name in folders.take(60) {
        let Some(inner) = look.list(name) else {
            continue;
        };
        let programs: Vec<&str> = inner.with("exe").filter(|name| !never(name)).collect();
        if programs.is_empty() {
            continue;
        }
        let unity = inner.folders.iter().any(|name| {
            name.strip_suffix("_Data")
                .is_some_and(|stem| inner.file(&format!("{stem}.exe")).is_some())
        });
        if unity {
            return true;
        }
        let own = programs
            .iter()
            .any(|name| related(stem(name), stem(&main.name)));
        others += usize::from(!own && programs.iter().any(|program| related(stem(program), name)));
    }
    others >= 2
}

/// 软件文件夹的资料：主程序里写的，加上文件夹名里的。
pub fn facts(look: &Look, lead: &str) -> Facts {
    if super::bundle::is_inside(lead) {
        return super::bundle::facts(look, lead).finish(stem(&look.name()));
    }
    let mut facts = program_facts(&look.path(lead));
    let named = read_folder_name(&look.name());
    facts.version = facts.version.or(named.version);
    facts.installer = Some(PORTABLE);
    // 程序里没写名字时，文件夹的名字比程序的文件名好认。
    if facts.title.is_none() && related(stem(lead), &named.title) {
        facts.title = Some(named.title);
    }
    facts.finish(stem(lead))
}

pub fn program_facts(path: &Path) -> Facts {
    pe::read(path, false).unwrap_or_else(|error| {
        eprintln!("program not read {}: {error}", path.display());
        Facts {
            platform: Some(crate::facts::WINDOWS),
            ..Facts::default()
        }
    })
}
