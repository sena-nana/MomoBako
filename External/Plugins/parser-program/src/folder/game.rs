//! 游戏文件夹的资料：先看引擎自己的配置，再看程序里写的，最后看文件夹的名字。

use std::sync::LazyLock;

use momobako_mutsuki_plugin_sdk::candidates::put_text;
use regex::Regex;
use serde_json::{Map, Value};

use super::look::{extension, stem, Look};
use super::software::program_facts;
use super::web::Page;
use super::Found;
use crate::facts::{Facts, ARM64, BITS_32, BITS_64, LINUX, WINDOWS};
use crate::naming::{self, read_folder_name};
use crate::source::small_file;
use crate::text::{one_line, short};

/// 游戏比软件多一项语言。
#[derive(Default)]
pub struct Game {
    pub facts: Facts,
    pub language: Option<&'static str>,
}

impl Game {
    pub fn fields(&self) -> Map<String, Value> {
        let mut fields = self.facts.fields();
        put_text(&mut fields, "language", self.language.unwrap_or_default());
        fields
    }
}

/// 引擎自己的配置里写的。
#[derive(Default)]
struct Stated {
    title: Option<String>,
    developer: Option<String>,
    version: Option<String>,
    language: Option<&'static str>,
}

pub fn facts(look: &Look, found: &Found) -> Game {
    let lead = found.lead.as_str();
    let named = read_folder_name(&look.name());
    let mut stated = found
        .engine
        .map(|engine| stated(look, engine, lead))
        .unwrap_or_default();
    let shop = shop_title(look);
    let mut facts = match extension(lead).as_str() {
        "exe" => program_facts(&look.path(lead)),
        "x86_64" => linux(BITS_64),
        "x86" => linux(BITS_32),
        "arm64" => linux(ARM64),
        "sh" => Facts {
            platform: Some(LINUX),
            ..Facts::default()
        },
        _ if super::bundle::is_inside(lead) => super::bundle::facts(look, lead),
        "html" => Facts {
            platform: Some("网页"),
            ..Facts::default()
        },
        "ldb" | "win" => Facts {
            platform: Some(WINDOWS),
            ..Facts::default()
        },
        _ => Facts::default(),
    };
    // 引擎的通用程序写的是引擎自己的名字、公司和版本，那些不是游戏的。
    let shared = found
        .engine
        .is_some_and(|engine| shares_program(engine, lead));
    if shared {
        facts.title = None;
        facts.vendor = None;
        facts.version = None;
        facts.released = None;
    }
    let title = [stated.title.take(), shop, facts.title.take()];
    let mut title = title.into_iter().flatten().map(|title| one_line(&title));
    let title = title.find(|title| !title.is_empty() && !is_placeholder(title));
    let title = title
        .map(|title| naming::product(&title, None))
        .unwrap_or(named.title);
    Game {
        language: stated.language.or_else(|| language_of_name(&look.name())),
        facts: Facts {
            title: Some(title),
            vendor: stated.developer.or(facts.vendor),
            version: stated
                .version
                .or(named.version)
                .or(facts.version)
                .as_deref()
                .and_then(naming::version),
            // 便携版、最低系统这些对游戏没有意义。
            installer: None,
            game: true,
            ..facts
        },
    }
}

fn linux(architecture: &'static str) -> Facts {
    Facts {
        platform: Some(LINUX),
        architecture: Some(architecture),
        ..Facts::default()
    }
}

/// 所有游戏用的都是同一个程序的引擎；改了名字的程序多半也改了里面的资料，Unity 和 Unreal 打包时会写。
fn shares_program(engine: &str, lead: &str) -> bool {
    let own = [
        "Unity",
        "Unreal Engine",
        "GameMaker",
        "Godot",
        "MonoGame",
        "KiriKiri",
        "Source",
    ];
    let plain = [
        "game",
        "nw",
        "rpg_rt",
        "bgi",
        "siglusengine",
        "cs2",
        "love",
        "krkr",
        "tvpwin32",
    ];
    let name = stem(lead).to_lowercase();
    !own.contains(&engine) || plain.contains(&name.as_str())
}

/// 新建项目时的默认名字。
fn is_placeholder(title: &str) -> bool {
    let known = [
        "untitled",
        "project1",
        "project2",
        "newproject",
        "myproject",
        "game",
        "title",
        "tyranoscript",
        "defaultcompany",
        "newunityproject",
        "rmmzgame",
        "rmmvgame",
        "kadokawargssplayer",
        "tyranobuilder",
        "無題",
        "新規プロジェクト",
        "新建项目",
    ];
    known.contains(&naming::key(title).as_str())
}

/// GOG 的安装会留下一份写着名字的 JSON。
fn shop_title(look: &Look) -> Option<String> {
    let list = look.list("")?;
    let name = list
        .files
        .iter()
        .find(|name| name.starts_with("goggame-") && name.ends_with(".info"))?;
    let info: Value = serde_json::from_str(&look.text(name)?).ok()?;
    info.get("name")?.as_str().map(String::from)
}

fn ini(text: &str, wanted: &str) -> Option<String> {
    let mut pairs = text.lines().filter_map(|line| line.split_once('='));
    let (_, value) = pairs.find(|(key, _)| key.trim().eq_ignore_ascii_case(wanted))?;
    let value = one_line(value.trim().trim_matches('"'));
    (!value.is_empty()).then_some(value)
}

fn stated(look: &Look, engine: &str, lead: &str) -> Stated {
    match engine {
        "RPG Maker MZ" | "RPG Maker MV" => maker(look),
        "RPG Maker 2000/2003" => Stated {
            title: look
                .text("RPG_RT.ini")
                .and_then(|text| ini(&text, "GameTitle")),
            ..Stated::default()
        },
        "RPG Maker XP" | "RPG Maker VX" | "RPG Maker VX Ace" | "WOLF RPG Editor" => Stated {
            title: look.text("Game.ini").and_then(|text| ini(&text, "Title")),
            ..Stated::default()
        },
        "Unity" => unity(look, lead),
        "Ren'Py" => renpy(look),
        "TyranoBuilder" => tyrano(look),
        "Construct 2" | "Construct 3" | "Phaser" | "Electron" => package(look, &Page::find(look)),
        "NScripter" => nscripter(look),
        _ => Stated::default(),
    }
}

/// 公司和产品名各占一行；存档位置也由它们决定。
pub fn unity_names(look: &Look, lead: &str) -> Option<(String, String)> {
    let data = if super::bundle::is_inside(lead) {
        "Contents/Resources/Data".to_string()
    } else {
        format!("{}_Data", stem(lead))
    };
    let info = look.text(&format!("{data}/app.info"))?;
    let mut lines = info.lines().map(str::trim);
    let (company, product) = (lines.next()?, lines.next()?);
    (!product.is_empty()).then(|| (company.to_string(), product.to_string()))
}

fn unity(look: &Look, lead: &str) -> Stated {
    let Some((company, product)) = unity_names(look, lead) else {
        return Stated::default();
    };
    Stated {
        title: Some(product),
        developer: Some(company).filter(|name| !name.is_empty() && !is_placeholder(name)),
        ..Stated::default()
    }
}

fn package(look: &Look, page: &Option<Page>) -> Stated {
    let package = page
        .as_ref()
        .and_then(|page| page.json(look, "package.json"));
    let Some(package) = package else {
        return Stated::default();
    };
    let text = |pointer: &str| {
        let text = one_line(package.pointer(pointer)?.as_str()?);
        (!text.is_empty()).then_some(text)
    };
    Stated {
        title: text("/window/title")
            .or_else(|| text("/productName"))
            .or_else(|| text("/name")),
        developer: text("/author/name").or_else(|| text("/author")),
        version: None,
        language: None,
    }
}

fn maker(look: &Look) -> Stated {
    let page = Page::find(look);
    let package = package(look, &page);
    let system = page.as_ref().and_then(|page| {
        let paths = ["data/System.json", "www/data/System.json"];
        paths.into_iter().find_map(|path| page.json(look, path))
    });
    let text = |key: &str| system.as_ref()?.get(key)?.as_str().map(one_line);
    Stated {
        title: text("gameTitle")
            .filter(|title| !title.is_empty())
            .or(package.title),
        language: text("locale").and_then(|locale| language(&locale)),
        ..Stated::default()
    }
}

/// 脚本常常只留下编译过的，那时只能靠文件夹名。
fn renpy(look: &Look) -> Stated {
    let find = |text: &str, key: &str| {
        let line = text.lines().find_map(|line| {
            line.trim()
                .strip_prefix("define ")?
                .trim()
                .strip_prefix(key)?
                .trim()
                .strip_prefix('=')
        })?;
        let quote = line.find(['"', '\''])?;
        let rest = &line[quote + 1..];
        let end = rest.find(char::from(line.as_bytes()[quote]))?;
        Some(one_line(&rest[..end])).filter(|text| !text.is_empty())
    };
    let options = look.text("game/options.rpy").unwrap_or_default();
    Stated {
        title: find(&options, "config.name"),
        version: find(&options, "config.version"),
        ..Stated::default()
    }
}

fn tyrano(look: &Look) -> Stated {
    let page = Page::find(look);
    let config = page
        .as_ref()
        .and_then(|page| page.text(look, "data/system/Config.tjs"));
    let title = config.as_deref().and_then(|text| {
        let line = text.lines().find(|line| line.contains("System.title"))?;
        ini(
            line.trim_end().trim_end_matches(';'),
            line.split('=').next()?.trim(),
        )
    });
    let package = package(look, &page);
    Stated {
        title: title.or(package.title),
        ..package
    }
}

/// 脚本的每个字节都和 0x84 异或过，`caption` 一句写着窗口标题。
fn nscripter(look: &Look) -> Stated {
    static CAPTION: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?m)^\s*caption\s+"([^"\r\n]+)""#).expect("pattern"));
    const MOST: u64 = 32 * 1024 * 1024;
    let script = look
        .file("nscript.dat")
        .and_then(|name| small_file(&look.path(&name), MOST).ok());
    let plain: Vec<u8> = script
        .unwrap_or_default()
        .iter()
        .map(|byte| byte ^ 0x84)
        .collect();
    let text = crate::text::decode(&plain);
    Stated {
        title: CAPTION.captures(&text).map(|found| short(&found[1], 120)),
        ..Stated::default()
    }
}

fn language(code: &str) -> Option<&'static str> {
    Some(match code.to_lowercase().get(..2)? {
        "zh" => "中文",
        "ja" => "日文",
        "en" => "英文",
        "ko" => "韩文",
        _ => return None,
    })
}

fn language_of_name(name: &str) -> Option<&'static str> {
    let words = [
        ("中文", ["汉化", "漢化", "中文", "简体", "官中"]),
        ("日文", ["日文", "日语", "日本語", "生肉", "japanese"]),
        ("英文", ["英文", "英语", "english", "[eng]", "(eng)"]),
    ];
    let name = name.to_lowercase();
    let found = words
        .iter()
        .find(|(_, words)| words.iter().any(|word| name.contains(word)));
    found.map(|(language, _)| *language)
}
