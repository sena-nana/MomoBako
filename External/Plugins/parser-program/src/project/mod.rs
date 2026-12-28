//! 代码项目：靠清单文件认，资料从清单、README 和源文件里读。

use momobako_mutsuki_plugin_sdk::candidates::put_text;
use serde_json::{json, Map, Value};

use crate::folder::look::{extension, join, Listing, Look};
use crate::folder::software::is_media_kind;
use crate::text::{one_line, short};

pub mod git;
pub mod language;
mod license;
mod manifest;
mod pack;
pub mod readme;

/// 清单文件，越靠前越能代表整个项目；主文件也按这个次序选。
const MANIFESTS: [&str; 25] = [
    "Cargo.toml",
    "package.json",
    "pyproject.toml",
    "setup.py",
    "go.mod",
    "pom.xml",
    "build.gradle.kts",
    "build.gradle",
    "settings.gradle.kts",
    "settings.gradle",
    "CMakeLists.txt",
    "pubspec.yaml",
    "composer.json",
    "Gemfile",
    "Package.swift",
    "project.godot",
    "mix.exs",
    "build.sbt",
    "deno.json",
    "build.zig",
    "meson.build",
    "setup.cfg",
    "Pipfile",
    "stack.yaml",
    "Makefile.am",
];
/// 名字不固定的清单，按扩展名认。
const MANIFEST_KINDS: [&str; 8] = [
    "uproject", "sln", "slnx", "csproj", "fsproj", "vbproj", "vcxproj", "cabal",
];
/// 光有这几个时还要看见源文件，别处也会有同名的。
const WEAK: [&str; 3] = ["Makefile", "requirements.txt", "configure.ac"];

const SUMMARY: usize = 160;

/// 文件夹的最外面是不是一个项目。
pub fn is_one(look: &Look, list: &Listing) -> bool {
    let own = list
        .folder(".git")
        .is_some_and(|_| look.file(".git/HEAD").is_some())
        || list.file(".git").is_some();
    if own {
        // 用 git 管着的笔记和素材不是代码项目。
        return manifest_name(list).is_some()
            || unity(look, list)
            || xcode(list).is_some()
            || has_code(look, list);
    }
    let marked = manifest_name(list).is_some()
        || unity(look, list)
        || xcode(list).is_some()
        || (WEAK.iter().any(|name| list.file(name).is_some()) && has_code(look, list));
    marked
        && !is_shelf(look, list)
        && !is_program(list)
        && (is_engine(look, list) || xcode(list).is_some() || !is_material(look))
}

/// 放项目的地方：自己没有版本库，里面有两个以上各自有。随手装过一次依赖就会在这种地方留下 package.json。
fn is_shelf(look: &Look, list: &Listing) -> bool {
    let own = |name: &&String| {
        look.list(name)
            .is_some_and(|list| list.folder(".git").is_some() || list.file(".git").is_some())
    };
    let folders = list
        .folders
        .iter()
        .filter(|name| !name.starts_with('.') && *name != "node_modules");
    folders.take(200).filter(own).take(2).count() == 2
}

/// 游戏引擎的项目，素材比源文件多得多也正常。
fn is_engine(look: &Look, list: &Listing) -> bool {
    unity(look, list)
        || list.files.iter().any(|name| {
            let name = name.to_lowercase();
            name == "project.godot" || name.ends_with(".uproject")
        })
}

/// 主要放着图片和视频，源文件没几个的，是素材文件夹。装依赖带来的不看。
fn is_material(look: &Look) -> bool {
    const ENOUGH: usize = 10;
    const MOST: usize = 3_000;
    let (mut media, mut code, mut seen) = (0, 0, 0);
    let mut folders = vec![(String::new(), 0)];
    while let Some((folder, depth)) = folders.pop() {
        let Some(list) = look.list(&folder) else {
            continue;
        };
        for name in &list.files {
            seen += 1;
            let kind = extension(name);
            media += usize::from(is_media_kind(&kind));
            code += usize::from(language::of(name).is_some());
        }
        if seen > MOST {
            break;
        }
        let inner = list
            .folders
            .iter()
            .filter(|name| !name.starts_with('.') && *name != "node_modules");
        if depth < 4 {
            folders.extend(inner.map(|name| (join(&folder, name), depth + 1)));
        }
    }
    media >= ENOUGH && media > code * 5
}

/// 打包好的 NW.js 程序也带着 package.json。
fn is_program(list: &Listing) -> bool {
    let runtime = [
        "nw.dll",
        "nw.pak",
        "nw_100_percent.pak",
        "chrome_100_percent.pak",
    ];
    runtime.iter().any(|name| list.file(name).is_some())
}

fn unity(look: &Look, list: &Listing) -> bool {
    list.folder("Assets").is_some() && look.file("ProjectSettings/ProjectVersion.txt").is_some()
}

fn xcode(list: &Listing) -> Option<&str> {
    let mut names = list.folders.iter().map(String::as_str);
    names.find(|name| extension(name) == "xcodeproj")
}

/// 最外面或第一层里有源文件。
fn has_code(look: &Look, list: &Listing) -> bool {
    let code = |list: &Listing| {
        list.files.iter().any(|name| {
            language::of(name).is_some_and(|found| found.0 != "HTML" && found.0 != "CSS")
        })
    };
    let folders = list
        .folders
        .iter()
        .filter(|name| !name.starts_with('.') && !language::skipped(name));
    code(list)
        || folders
            .take(60)
            .any(|name| look.list(name).is_some_and(|list| code(&list)))
}

fn manifest_name(list: &Listing) -> Option<&str> {
    let named = MANIFESTS.iter().find_map(|name| list.file(name));
    named.or_else(|| {
        MANIFEST_KINDS
            .iter()
            .find_map(|kind| list.with(kind).next())
    })
}

/// 主文件：清单，README，再没有就按名字排第一个普通文件。隐藏的文件和文件夹宿主不收，不能选。
pub fn lead(look: &Look, list: &Listing) -> Option<String> {
    if let Some(name) = manifest_name(list) {
        return Some(name.to_string());
    }
    if unity(look, list) {
        return look.file("ProjectSettings/ProjectVersion.txt");
    }
    if let Some(name) = readme::best(list) {
        return Some(name.to_string());
    }
    if let Some(name) = xcode(list) {
        if let Some(file) = look.file(&join(name, "project.pbxproj")) {
            return Some(file);
        }
    }
    first_file(look, "", 0)
}

fn first_file(look: &Look, folder: &str, depth: usize) -> Option<String> {
    let list = look.list(folder)?;
    if let Some(name) = list.files.iter().find(|name| !name.starts_with('.')) {
        return Some(join(folder, name));
    }
    if depth >= 4 {
        return None;
    }
    let mut folders = list.folders.iter();
    folders.find_map(|name| {
        let closed = name.starts_with('.') || language::skipped(name);
        if closed {
            None
        } else {
            first_file(look, &join(folder, name), depth + 1)
        }
    })
}

/// 同步时写的字段。
pub fn fields(look: &Look) -> Map<String, Value> {
    let list = look.list("").unwrap_or_default();
    let about = manifest::read(look, &list);
    let readme = readme::best(&list).and_then(|name| Some((name, look.text(name)?)));
    let page = readme.map(|(name, text)| readme::read(&text, extension(name) == "rst"));
    let page = page.unwrap_or_default();
    // 清单里的名字多半全是小写，说明的标题说的是同一个名字时用标题的写法。
    let same = |a: &str, b: &str| crate::naming::key(a) == crate::naming::key(b);
    let title = match (about.name.filter(|name| !is_generic(name)), page.title) {
        (Some(name), Some(title)) if same(&name, &title) => Some(title),
        (name, title) => name.or(title),
    };
    let mut fields = Map::new();
    put_text(
        &mut fields,
        "title",
        &short(&title.unwrap_or_else(|| look.name()), 120),
    );
    let summary = about.summary.or(page.summary).map(|text| one_line(&text));
    put_text(
        &mut fields,
        "summary",
        &short(&summary.unwrap_or_default(), SUMMARY),
    );
    let scan = language::scan(&look.root);
    if let Some(first) = scan.languages.first() {
        put_text(&mut fields, "language", first.name);
        fields.insert("languages".into(), json!(scan.languages));
    }
    put_text(
        &mut fields,
        "framework",
        about.framework.unwrap_or_default(),
    );
    put_text(
        &mut fields,
        "packageManager",
        about.packager.unwrap_or_default(),
    );
    // 清单里写的是短名；整段抄进去的不要，看许可文件。
    let stated = about.license.filter(|text| text.chars().count() <= 40);
    let stated = stated.map(|text| text.trim_end_matches(" License").to_string());
    let license = stated.or_else(|| license::of_folder(look, &list));
    put_text(
        &mut fields,
        "license",
        &short(&license.unwrap_or_default(), 60),
    );
    put_text(
        &mut fields,
        "version",
        &short(&about.version.unwrap_or_default(), 60),
    );
    let homepage = about.homepage.filter(|url| url.starts_with("http"));
    put_text(&mut fields, "sourceUrl", &homepage.unwrap_or_default());
    fields
}

/// 模板里的名字，说明不了是什么项目。
fn is_generic(name: &str) -> bool {
    let names = [
        "app",
        "application",
        "frontend",
        "backend",
        "client",
        "server",
        "web",
        "website",
        "root",
        "workspace",
        "monorepo",
        "project",
        "myapp",
        "myproject",
        "demo",
        "example",
        "test",
        "src",
        "main",
        "vitevuestarter",
        "vitereacttypescriptstarter",
        "package",
        "solution",
        "parent",
        "vite",
        "helloworld",
    ];
    let key = crate::naming::key(name);
    key.is_empty() || names.contains(&key.as_str())
}
