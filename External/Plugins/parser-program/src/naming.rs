//! 收拾名字：把版本号、架构、「安装包」这些从标题里拿出去，同一款软件的不同版本才会得到同一个标题。

use std::sync::LazyLock;

use regex::Regex;

use crate::text::one_line;

/// 标题最多这么多字，更长的多半不是名字。
const MAX_TITLE: usize = 120;

fn pattern(text: &str) -> Regex {
    // 都是写死的表达式，测试会走到每一条。
    Regex::new(text).expect("pattern")
}

/// 两段以上的数字，前面可以有 v，后面可以带 beta 之类。前面紧挨着数字或点的不算（那是半截）。
static VERSION: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"(?i)(?:^|[^0-9.]\.?)((?:v(?:er)?\.?\s?)?(\d{1,8}(?:\.\d{1,8}){1,5}(?:[-_. ]?(?:alpha|beta|rc|preview|pre|nightly|canary|dev)[-_.]?\d*|[a-z]\d{0,2}(?:$|[^a-z0-9]))?))",
    )
});
/// 只有一段的版本要写明是版本：`v3`、`Ver 2`、`版本 5`。
static SHORT_VERSION: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"(?i)(?:^|[\s_\-.(\[（【])((?:v(?:er(?:sion)?)?\.?\s?|版本\s?)(\d{1,6}))(?:$|[\s_\-.)\]）】])",
    )
});
/// 文件名里说平台、架构和怎么装的词。
static NOISE: LazyLock<Regex> = LazyLock::new(|| {
    pattern(concat!(
        r"(?i)(?:^|[\s_\-.,(\[（【+])(",
        r"x64|x86[_-]64|x86|x32|amd64|arm64(?:-v8a)?|aarch64|armhf|armeabi(?:-v7a)?|i[36]86|ia32|(?:32|64)[- ]?bits?|(?:32|64)\s?位|",
        r"win(?:dows)?(?:[-_ ]?(?:x64|x86|32|64|arm64|xp|7|8|10|11))?|macos|mac|osx|darwin|linux(?:32|64)?|android|universal|",
        r"setup|installer|install|portable|noarch|standalone|offline|online|user|system|full|release|stable|latest|",
        r"安装包|安装程序|安装版|绿色版|便携版|绿色|免安装|单文件|官方版|正式版|最新版|离线版",
        r")(?:$|[\s_\-.,)\]）】+])",
    ))
});
/// 开头就说怎么装的词，拿掉后面才是名字。
static LEADING: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?i)^(?:setup|installer|install|安装包|安装程序)[\s_\-.]+"));
/// 连在名字后面的：`VSCodeSetup`、`FooPortable`。
static GLUED: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"^(.*[A-Za-z0-9\p{Han}]{2})(?:(?:User|System)?(?:Setup|Installer|Portable)|安装包|安装程序|便携版|绿色版)$",
    )
});
/// 产品名末尾说架构和安装的词。
static PRODUCT_TAIL: LazyLock<Regex> = LazyLock::new(|| {
    pattern(concat!(
        r"(?i)[\s\-–—_,:]+(?:x64|x86|x86_64|amd64|arm64|aarch64|(?:32|64)[- ]?bits?|(?:32|64)\s?位|win(?:32|64)|",
        r"setup(?:\s(?:wizard|program|application))?|installer|installation(?:\s(?:wizard|program|package))?|portable(?:\sedition)?|",
        r"安装包|安装程序|安装向导|安装版|便携版|绿色版|v(?:er(?:sion)?)?\.?)$",
    ))
});
/// 括号里只说架构、语言或版本的整个去掉。
static PRODUCT_GROUP: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"(?i)\s*[(\[（【](?:[^)\]）】]*\b(?:x64|x86|x86_64|amd64|arm64|aarch64|(?:32|64)[- ]?bits?|portable|user)\b[^)\]）】]*|(?:32|64)\s?位[^)\]）】]*|v?\d+(?:\.\d+)+[^)\]）】]*|[a-z]{2}-[a-z]{2})[)\]）】]",
    )
});
static PRODUCT_VERSION: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"(?i)(?:^|[\s\-–—_])(?:v(?:er(?:sion)?)?\.?\s?)?\d+(?:\.\d+){1,5}(?:[-+.]?[a-z0-9]+)*(?:$|\s)",
    )
});
/// 游戏文件夹名里说来源、语言和进度的方括号。
static FOLDER_TAG: LazyLock<Regex> = LazyLock::new(|| {
    pattern(concat!(
        r"(?i)[\[(（【](?:[RBV]J\d{6,8}|\d{6}|[^\])）】]*(?:汉化|漢化|中文|中字|简体|繁体|官中|机翻|完结|完結|",
        r"steam|gog|dlsite|dmm|安卓|windows|\bpc\b|android|\bver\.|\bv\d|\d\.\d|步兵|无修|日文|日语|英文|英语|",
        r"english|chinese|japanese)[^\])）】]*)[\])）】]",
    ))
});

/// 从文件名里认出来的。
#[derive(Debug, Default, PartialEq)]
pub struct Named {
    pub title: String,
    pub version: Option<String>,
    pub platform: Option<&'static str>,
    pub architecture: Option<&'static str>,
}

/// 读一个去掉扩展名的文件名。
///
/// 先找版本号：它前面的是名字，再从名字里第一个说平台、架构、安装的词那里截断。
pub fn read_name(stem: &str) -> Named {
    let stem = one_line(stem);
    let (spot, version) = match find_version(&stem) {
        Some((spot, version)) => (spot, Some(version)),
        None => (stem.len(), None),
    };
    let mut title = cut(&stem[..spot]);
    if !has_name(&title) && version.is_some() {
        // 版本写在最前面的：`1.2.3-foo`。
        let rest = VERSION.replace(&stem, " ");
        title = cut(&rest);
    }
    if !has_name(&title) {
        title = stem.clone();
    }
    Named {
        title: limited(title),
        version,
        platform: platform(&stem),
        architecture: architecture(&stem),
    }
}

/// 文件夹名里的标题：先拿掉说来源、语言、版本的方括号。
pub fn read_folder_name(name: &str) -> Named {
    let plain = one_line(&FOLDER_TAG.replace_all(name, " "));
    let mut named = read_name(if has_name(&plain) { &plain } else { name });
    if named.version.is_none() {
        named.version = find_version(name).map(|(_, version)| version);
    }
    named.platform = platform(name);
    named.architecture = architecture(name);
    named
}

fn has_name(title: &str) -> bool {
    title.chars().any(char::is_alphabetic)
}

/// 版本从哪里开始（连同前面的 v），写成什么。
fn find_version(text: &str) -> Option<(usize, String)> {
    let long = VERSION.captures(text);
    let found = long.or_else(|| SHORT_VERSION.captures(text))?;
    // 第一组连着前面的 v，第二组只有版本。
    let version = found.get(2)?.as_str();
    let version = version.trim_end_matches(|c: char| !c.is_ascii_alphanumeric());
    Some((found.get(1)?.start(), version.to_string()))
}

/// 从第一个说平台、架构、安装的词那里截断。开头的那种词拿掉，不截断。
fn cut(text: &str) -> String {
    let text = LEADING.replace(text, "");
    let trim = |text: &str| {
        // 成对的括号留着，`[社团] 名字` 的开头不是多余的。
        let paired = [('[', ']'), ('(', ')'), ('（', '）'), ('【', '】')];
        let paired = paired
            .iter()
            .any(|(open, close)| text.trim_start().starts_with(*open) && text.contains(*close));
        let extra = |c: char| c.is_whitespace() || "-_.,+([（【&~".contains(c);
        let text = text.trim_end_matches(extra);
        if paired {
            text.trim_start()
        } else {
            text.trim_start_matches(extra)
        }
        .to_string()
    };
    let mut title = trim(&text);
    let mut from = 0;
    while let Some(found) = NOISE.captures_at(&title, from) {
        let Some(word) = found.get(1) else { break };
        let before = trim(&title[..word.start()]);
        if has_name(&before) {
            title = before;
            break;
        }
        from = word.end();
        if from >= title.len() {
            break;
        }
    }
    if let Some(found) = GLUED.captures(&title) {
        title = trim(&found[1]);
    }
    if !title.contains(' ') {
        title = title.replace('_', " ");
    }
    one_line(&title.replace('_', " "))
}

fn limited(title: String) -> String {
    title
        .chars()
        .take(MAX_TITLE)
        .collect::<String>()
        .trim()
        .to_string()
}

/// 产品名里拿掉版本、架构和「安装程序」。`version` 是已经读到的版本，产品名末尾只写了它的头一段时也拿掉。
pub fn product(name: &str, version: Option<&str>) -> String {
    let name = one_line(name);
    let mut title = PRODUCT_GROUP.replace_all(&name, "").trim().to_string();
    // 版本后面常跟着架构和语言，都不是名字。版本在最前面的不截。
    if let Some(found) = PRODUCT_VERSION
        .find(&title)
        .filter(|found| found.start() > 0)
    {
        title.truncate(found.start());
    }
    loop {
        let trimmed =
            title.trim_end_matches(|c: char| c.is_whitespace() || "-–—_,:.®™".contains(c));
        let shorter = PRODUCT_TAIL.replace(trimmed, "").into_owned();
        if shorter == title {
            break;
        }
        title = shorter;
    }
    if let Some(found) = GLUED.captures(&title) {
        title = found[1].to_string();
    }
    let major = version.and_then(|version| version.split('.').next());
    if let Some((before, last)) = title.rsplit_once(' ') {
        if Some(last) == major && last.len() <= 3 && has_name(before) {
            title = before.trim_end().to_string();
        }
    }
    let title = title.trim().trim_end_matches(['®', '™']).trim_end();
    limited(if has_name(title) { title.into() } else { name })
}

/// 收拾版本：`1, 2, 3, 0` 和 `1.2.3.0+abc (x64)` 都写成 `1.2.3`。全是 0 的当作没有。
pub fn version(text: &str) -> Option<String> {
    static SPACED: LazyLock<Regex> = LazyLock::new(|| pattern(r"\s*,\s*"));
    static PLAIN: LazyLock<Regex> = LazyLock::new(|| {
        pattern(
            r"(?i)\d+(?:\.\d+)*(?:[-_. ]?(?:alpha|beta|rc|preview|pre|nightly|canary|dev)[-_.]?\d*(?:\.\d+)*|[a-z]\d{0,2}\b)?",
        )
    });
    let text = SPACED.replace_all(text.trim(), ".");
    let text = text.split('+').next().unwrap_or_default();
    let found = PLAIN.find(text)?.as_str();
    if !found.contains(|c: char| ('1'..='9').contains(&c)) {
        return None;
    }
    let mut parts: Vec<&str> = found.split('.').collect();
    while parts.len() > 3 && parts.last() == Some(&"0") {
        parts.pop();
    }
    Some(parts.join("."))
}

pub fn platform(name: &str) -> Option<&'static str> {
    static WORDS: LazyLock<[(Regex, &str); 4]> = LazyLock::new(|| {
        [
            (
                r"(?i)(?:^|[^a-z])(?:win(?:dows)?(?:[^a-z]|$)|win(?:32|64))",
                "Windows",
            ),
            (
                r"(?i)(?:^|[^a-z])(?:macos|mac|osx|darwin)(?:[^a-z]|$)",
                "macOS",
            ),
            (r"(?i)(?:^|[^a-z])linux(?:[^a-z]|$)", "Linux"),
            (r"(?i)(?:^|[^a-z])android(?:[^a-z]|$)|安卓", "Android"),
        ]
        .map(|(text, name)| (pattern(text), name))
    });
    WORDS
        .iter()
        .find(|(word, _)| word.is_match(name))
        .map(|(_, name)| *name)
}

pub fn architecture(name: &str) -> Option<&'static str> {
    static WORDS: LazyLock<[(Regex, &str); 5]> = LazyLock::new(|| {
        [
            (r"(?i)arm64|aarch64", "ARM64"),
            (r"(?i)armhf|armeabi|armv7", "ARM"),
            (
                r"(?i)x64|x86[_-]64|amd64|win64|linux64|(?:^|\D)64[- ]?(?:bit|位)",
                "64 位",
            ),
            (
                r"(?i)x86|i[36]86|ia32|win32|(?:^|\D)32[- ]?(?:bit|位)",
                "32 位",
            ),
            (r"(?i)(?:^|[^a-z])universal(?:[^a-z]|$)", "通用"),
        ]
        .map(|(text, name)| (pattern(text), name))
    });
    WORDS
        .iter()
        .find(|(word, _)| word.is_match(name))
        .map(|(_, name)| *name)
}

/// 只留字母和数字、全变小写，用来比两个名字是不是一回事。
pub fn key(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}
