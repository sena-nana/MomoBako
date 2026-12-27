//! 项目用了哪些语言：按源文件的字节数算比例，跳过生成的和第三方的文件夹。颜色和 GitHub 上看到的一样。

use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, Instant};

use momobako_mutsuki_plugin_sdk::disk;
use serde::Serialize;

use crate::folder::look::extension;

/// 最多看这么多文件、这么深、这么久。
const MAX_FILES: usize = 60_000;
const MAX_DEPTH: usize = 16;
const MAX_TIME: Duration = Duration::from_secs(6);
/// 超过这么大的源文件多半是生成的数据。
const MAX_SOURCE: u64 = 1024 * 1024;
/// 列出来的语言最多这么多种，剩下的合成「其他」。
const MAX_LISTED: usize = 7;

/// 扩展名、语言和颜色。只收写程序和网页的，数据和文档不算。
const LANGUAGES: [(&str, &str, &str); 78] = [
    ("rs", "Rust", "#dea584"),
    ("ts", "TypeScript", "#3178c6"),
    ("tsx", "TypeScript", "#3178c6"),
    ("mts", "TypeScript", "#3178c6"),
    ("cts", "TypeScript", "#3178c6"),
    ("js", "JavaScript", "#f1e05a"),
    ("jsx", "JavaScript", "#f1e05a"),
    ("mjs", "JavaScript", "#f1e05a"),
    ("cjs", "JavaScript", "#f1e05a"),
    ("vue", "Vue", "#41b883"),
    ("svelte", "Svelte", "#ff3e00"),
    ("astro", "Astro", "#ff5a03"),
    ("html", "HTML", "#e34c26"),
    ("htm", "HTML", "#e34c26"),
    ("css", "CSS", "#663399"),
    ("scss", "SCSS", "#c6538c"),
    ("sass", "Sass", "#a53b70"),
    ("less", "Less", "#1d365d"),
    ("py", "Python", "#3572A5"),
    ("pyw", "Python", "#3572A5"),
    ("ipynb", "Jupyter Notebook", "#DA5B0B"),
    ("go", "Go", "#00ADD8"),
    ("java", "Java", "#b07219"),
    ("kt", "Kotlin", "#A97BFF"),
    ("kts", "Kotlin", "#A97BFF"),
    ("scala", "Scala", "#c22d40"),
    ("groovy", "Groovy", "#4298b8"),
    ("gradle", "Gradle", "#02303a"),
    ("c", "C", "#555555"),
    ("h", "C", "#555555"),
    ("cpp", "C++", "#f34b7d"),
    ("cc", "C++", "#f34b7d"),
    ("cxx", "C++", "#f34b7d"),
    ("hpp", "C++", "#f34b7d"),
    ("hh", "C++", "#f34b7d"),
    ("hxx", "C++", "#f34b7d"),
    ("inl", "C++", "#f34b7d"),
    ("cs", "C#", "#178600"),
    ("fs", "F#", "#b845fc"),
    ("vb", "Visual Basic .NET", "#945db7"),
    ("xaml", "XAML", "#0c54c2"),
    ("m", "Objective-C", "#438eff"),
    ("mm", "Objective-C++", "#6866fb"),
    ("swift", "Swift", "#F05138"),
    ("dart", "Dart", "#00B4AB"),
    ("php", "PHP", "#4F5D95"),
    ("rb", "Ruby", "#701516"),
    ("erb", "HTML+ERB", "#701516"),
    ("pl", "Perl", "#0298c3"),
    ("lua", "Lua", "#000080"),
    ("sh", "Shell", "#89e051"),
    ("bash", "Shell", "#89e051"),
    ("zsh", "Shell", "#89e051"),
    ("ps1", "PowerShell", "#012456"),
    ("bat", "Batchfile", "#C1F12E"),
    ("cmd", "Batchfile", "#C1F12E"),
    ("gd", "GDScript", "#355570"),
    ("gdshader", "GDShader", "#478CBF"),
    ("glsl", "GLSL", "#5686a5"),
    ("hlsl", "HLSL", "#aace60"),
    ("shader", "ShaderLab", "#222c37"),
    ("wgsl", "WGSL", "#1a5e9a"),
    ("zig", "Zig", "#ec915c"),
    ("nim", "Nim", "#ffc200"),
    ("d", "D", "#ba595e"),
    ("hs", "Haskell", "#5e5086"),
    ("ml", "OCaml", "#ef7a08"),
    ("ex", "Elixir", "#6e4a7e"),
    ("exs", "Elixir", "#6e4a7e"),
    ("erl", "Erlang", "#B83998"),
    ("clj", "Clojure", "#db5855"),
    ("jl", "Julia", "#a270ba"),
    ("r", "R", "#198CE7"),
    ("asm", "Assembly", "#6E4C13"),
    ("s", "Assembly", "#6E4C13"),
    ("pas", "Pascal", "#E3F171"),
    ("tex", "TeX", "#3D6117"),
    ("rpy", "Ren'Py", "#ff7f7f"),
];
const OTHER: (&str, &str) = ("其他", "#ededed");

/// 装着第三方代码或生成结果的文件夹，体积和语言都不算它们。
const SKIPPED: [&str; 25] = [
    "node_modules",
    "bower_components",
    "target",
    "dist",
    "build",
    "out",
    "output",
    "vendor",
    "third_party",
    "thirdparty",
    "third-party",
    "venv",
    "virtualenv",
    "env",
    "__pycache__",
    "site-packages",
    "pods",
    "deriveddata",
    "coverage",
    "intermediate",
    "intermediates",
    "obj",
    "cmake-build-debug",
    "cmake-build-release",
    "binaries",
];
/// 隐藏的文件夹里这几个也是生成的，要报出来；别的隐藏文件夹只是不看。
const HIDDEN: [&str; 8] = [
    ".venv",
    ".next",
    ".nuxt",
    ".gradle",
    ".dart_tool",
    ".tox",
    ".svelte-kit",
    ".parcel-cache",
];
/// Unity 项目里的这几个是编辑器生成的，别的项目里是正经名字。
const UNITY: [&str; 4] = ["library", "temp", "logs", "usersettings"];

pub fn of(name: &str) -> Option<(&'static str, &'static str)> {
    let extension = extension(name);
    let found = LANGUAGES.iter().find(|(own, ..)| *own == extension)?;
    let whole = name.to_lowercase();
    // 压缩过的和锁文件不是手写的。
    let made = whole.contains(".min.")
        || whole.contains(".bundle.")
        || whole.ends_with(".g.dart")
        || whole.ends_with(".d.ts");
    (!made).then_some((found.1, found.2))
}

pub fn skipped(name: &str) -> bool {
    let name = name.to_lowercase();
    SKIPPED.contains(&name.as_str()) || HIDDEN.contains(&name.as_str())
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Language {
    pub name: &'static str,
    pub percent: f64,
    pub color: &'static str,
}

#[derive(Debug, Default)]
pub struct Scan {
    pub languages: Vec<Language>,
    /// 跳过的文件夹：显示的名字和绝对路径。
    pub skipped: Vec<(String, std::path::PathBuf)>,
}

pub fn scan(root: &Path) -> Scan {
    let mut walk = Walk {
        started: Instant::now(),
        files: 0,
        bytes: BTreeMap::new(),
        skipped: Vec::new(),
        unity: disk::is_dir(root.join("ProjectSettings")),
    };
    walk.folder(root, 0);
    Scan {
        languages: shares(walk.bytes),
        skipped: walk.skipped,
    }
}

struct Walk {
    started: Instant,
    files: usize,
    bytes: BTreeMap<&'static str, (u64, &'static str)>,
    skipped: Vec<(String, std::path::PathBuf)>,
    unity: bool,
}

impl Walk {
    fn folder(&mut self, path: &Path, depth: usize) {
        let entries = match disk::read_dir(path) {
            Ok(entries) => entries,
            Err(error) => {
                eprintln!("folder not counted {}: {error}", path.display());
                return;
            }
        };
        let mut folders = Vec::new();
        let mut names: Vec<_> = Vec::new();
        for entry in entries {
            if self.files >= MAX_FILES || self.started.elapsed() > MAX_TIME {
                eprintln!("project too large to count: {}", path.display());
                return;
            }
            self.files += 1;
            let name = entry.file_name().to_string_lossy().into_owned();
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => folders.push(name),
                Ok(kind) if kind.is_file() => names.push((name, entry)),
                _ => {}
            }
        }
        let ends = |end: &str| names.iter().any(|(name, _)| extension(name) == end);
        let dotnet = ends("csproj") || ends("fsproj") || ends("vbproj");
        // 同一个文件夹里有 C++ 的源文件时，`.h` 也算 C++。
        let plus = ends("cpp") || ends("cc") || ends("cxx") || ends("hpp");
        for (name, entry) in names {
            let Some((language, color)) = of(&name) else {
                continue;
            };
            let size = entry.metadata().map_or(0, |info| info.len());
            // `.ts` 也是一种视频，大的不会是代码。
            if size > MAX_SOURCE {
                continue;
            }
            // Qt 的翻译文件也叫 `.ts`，是 XML。
            if language == "TypeScript" && is_xml(&entry.path()) {
                continue;
            }
            let (language, color) = match language {
                "C" if plus => ("C++", "#f34b7d"),
                _ => (language, color),
            };
            self.bytes.entry(language).or_insert((0, color)).0 += size;
        }
        folders.sort();
        for name in folders {
            let own = name.to_lowercase();
            let inner = path.join(&name);
            let made = skipped(&name)
                || (self.unity && depth == 0 && UNITY.contains(&own.as_str()))
                || (dotnet && own == "bin");
            if made {
                self.skipped.push((name, inner));
            } else if !name.starts_with('.') && depth < MAX_DEPTH {
                self.folder(&inner, depth + 1);
            }
        }
    }
}

fn is_xml(path: &Path) -> bool {
    let head = crate::source::Source::open(path).and_then(|source| source.read_some(0, 64));
    let head = head.unwrap_or_default();
    ["<?xml", "<!DOCTYPE TS"]
        .iter()
        .any(|start| crate::text::decode(&head).starts_with(start))
}

/// 换成百分数，一位小数，多的在前；太多种时末尾合成一项。
fn shares(bytes: BTreeMap<&'static str, (u64, &'static str)>) -> Vec<Language> {
    let all: u64 = bytes.values().map(|(bytes, _)| bytes).sum();
    if all == 0 {
        return Vec::new();
    }
    let mut sorted: Vec<_> = bytes.into_iter().collect();
    sorted.sort_by_key(|(name, (bytes, _))| (std::cmp::Reverse(*bytes), *name));
    let percent = |bytes: u64| (bytes as f64 * 1000.0 / all as f64).round() / 10.0;
    let mut rest = 0;
    let mut languages = Vec::new();
    for (name, (bytes, color)) in sorted {
        if languages.len() < MAX_LISTED && percent(bytes) >= 0.1 {
            languages.push(Language {
                name,
                percent: percent(bytes),
                color,
            });
        } else {
            rest += bytes;
        }
    }
    if percent(rest) >= 0.1 {
        languages.push(Language {
            name: OTHER.0,
            percent: percent(rest),
            color: OTHER.1,
        });
    }
    languages
}

/// 几个文件夹一共多大、有几个文件，其中宿主收进库的又有多少。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Weight {
    pub bytes: u64,
    pub files: usize,
    pub listed_bytes: u64,
    pub listed_files: usize,
}

/// 宿主扫描时不收的文件夹。
fn unlisted(path: &Path) -> bool {
    let name = path.file_name().unwrap_or_default();
    name.eq_ignore_ascii_case("node_modules") || name.eq_ignore_ascii_case(".git")
}

/// 几个文件夹一共多大。数不完时交回数到的。
pub fn weigh(folders: impl IntoIterator<Item = std::path::PathBuf>) -> Weight {
    const MAX_COUNTED: usize = 300_000;
    let started = Instant::now();
    // 收进库的先数：数不完时，页面要减的那部分尽量是全的。
    let (mut later, mut waiting): (Vec<_>, Vec<_>) =
        folders.into_iter().partition(|path| unlisted(path));
    let (mut weight, mut seen) = (Weight::default(), 0usize);
    loop {
        let next = waiting.pop().map(|folder| (folder, true));
        let Some((folder, counted)) = next.or_else(|| Some((later.pop()?, false))) else {
            break;
        };
        let Ok(entries) = disk::read_dir(&folder) else {
            continue;
        };
        for entry in entries {
            seen += 1;
            if seen > MAX_COUNTED || started.elapsed() > MAX_TIME {
                eprintln!("generated folders too large to count in full");
                return weight;
            }
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => {
                    let path = entry.path();
                    if counted && !unlisted(&path) {
                        waiting.push(path);
                    } else {
                        later.push(path);
                    }
                }
                Ok(kind) if kind.is_file() => {
                    let bytes = entry.metadata().map_or(0, |info| info.len());
                    weight.files += 1;
                    weight.bytes += bytes;
                    if counted {
                        weight.listed_files += 1;
                        weight.listed_bytes += bytes;
                    }
                }
                _ => {}
            }
        }
    }
    weight
}
