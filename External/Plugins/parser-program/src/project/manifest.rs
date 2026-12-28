//! 各种清单文件里写着的名字、描述、许可，和看得出来的框架与包管理器。

use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

use crate::folder::look::{extension, stem, Listing, Look};
use crate::text::one_line;

#[derive(Debug, Default)]
pub struct About {
    pub name: Option<String>,
    pub summary: Option<String>,
    pub version: Option<String>,
    pub license: Option<String>,
    pub homepage: Option<String>,
    pub framework: Option<&'static str>,
    pub packager: Option<&'static str>,
}

impl About {
    /// 自己没有的从另一份清单补。
    fn or(self, other: Self) -> Self {
        Self {
            name: self.name.or(other.name),
            summary: self.summary.or(other.summary),
            version: self.version.or(other.version),
            license: self.license.or(other.license),
            homepage: self.homepage.or(other.homepage),
            // 框架跟着头一份清单走：Rust 项目旁边放着文档网站的 package.json，不能算成网站框架。
            framework: self
                .framework
                .or(other.framework.filter(|_| self.packager.is_none())),
            packager: self.packager.or(other.packager),
        }
    }
}

/// 依赖的名字对应的框架，越靠前越具体。
const NODE: [(&str, &str); 22] = [
    ("next", "Next.js"),
    ("nuxt", "Nuxt"),
    ("@remix-run/react", "Remix"),
    ("gatsby", "Gatsby"),
    ("astro", "Astro"),
    ("@tauri-apps/api", "Tauri"),
    ("electron", "Electron"),
    ("expo", "Expo"),
    ("react-native", "React Native"),
    ("@angular/core", "Angular"),
    ("@sveltejs/kit", "SvelteKit"),
    ("svelte", "Svelte"),
    ("vitepress", "VitePress"),
    ("@docusaurus/core", "Docusaurus"),
    ("@nestjs/core", "NestJS"),
    ("solid-js", "Solid"),
    ("vue", "Vue"),
    ("preact", "Preact"),
    ("react", "React"),
    ("fastify", "Fastify"),
    ("koa", "Koa"),
    ("express", "Express"),
];
const RUST: [(&str, &str); 11] = [
    ("tauri", "Tauri"),
    ("bevy", "Bevy"),
    ("axum", "Axum"),
    ("actix-web", "Actix Web"),
    ("rocket", "Rocket"),
    ("leptos", "Leptos"),
    ("dioxus", "Dioxus"),
    ("yew", "Yew"),
    ("slint", "Slint"),
    ("iced", "Iced"),
    ("eframe", "egui"),
];
const PYTHON: [(&str, &str); 9] = [
    ("django", "Django"),
    ("fastapi", "FastAPI"),
    ("flask", "Flask"),
    ("streamlit", "Streamlit"),
    ("gradio", "Gradio"),
    ("scrapy", "Scrapy"),
    ("pyside6", "Qt"),
    ("pyqt5", "Qt"),
    ("pyqt6", "Qt"),
];
const PHP: [(&str, &str); 4] = [
    ("laravel/framework", "Laravel"),
    ("symfony/framework-bundle", "Symfony"),
    ("topthink/framework", "ThinkPHP"),
    ("yiisoft/yii2", "Yii"),
];
const GO: [(&str, &str); 6] = [
    ("github.com/wailsapp/wails", "Wails"),
    ("fyne.io/fyne", "Fyne"),
    ("github.com/gin-gonic/gin", "Gin"),
    ("github.com/labstack/echo", "Echo"),
    ("github.com/gofiber/fiber", "Fiber"),
    ("github.com/zeromicro/go-zero", "go-zero"),
];

fn text(value: Option<&Value>) -> Option<String> {
    let text = one_line(value?.as_str()?);
    (!text.is_empty()).then_some(text)
}

pub fn read(look: &Look, list: &Listing) -> About {
    let mut about = About::default();
    let has = |name: &str| list.file(name).is_some();
    // 引擎的项目文件最能说明问题，放在前面。
    if list.folder("Assets").is_some() && look.file("ProjectSettings/ProjectVersion.txt").is_some()
    {
        about = about.or(unity(look));
    }
    if let Some(name) = list.with("uproject").next() {
        about = about.or(unreal(look, name));
    }
    if has("project.godot") {
        about = about.or(godot(look));
    }
    if has("Cargo.toml") {
        about = about.or(cargo(look, list));
    }
    // PHP 和 Ruby 的网站都带着打包前端用的 package.json。
    if has("composer.json") {
        about = about.or(composer(look));
    }
    if has("Gemfile") {
        about = about.or(ruby(look));
    }
    if has("package.json") {
        about = about.or(node(look, list));
    }
    if has("pyproject.toml")
        || has("setup.py")
        || has("setup.cfg")
        || has("requirements.txt")
        || has("Pipfile")
    {
        about = about.or(python(look, list));
    }
    if has("go.mod") {
        about = about.or(go(look));
    }
    if has("pom.xml") {
        about = about.or(maven(look));
    }
    if [
        "build.gradle",
        "build.gradle.kts",
        "settings.gradle",
        "settings.gradle.kts",
    ]
    .iter()
    .any(|name| has(name))
    {
        about = about.or(gradle(look));
    }
    if has("pubspec.yaml") {
        about = about.or(pub_dev(look));
    }
    if has("Package.swift") {
        about.packager = about.packager.or(Some("SwiftPM"));
    }
    if has("Podfile") {
        about.packager = about.packager.or(Some("CocoaPods"));
    }
    if has("CMakeLists.txt") {
        about = about.or(cmake(look));
    }
    about.or(dotnet(look, list))
}

fn json(look: &Look, name: &str) -> Value {
    let text = look.text(name).unwrap_or_default();
    serde_json::from_str(text.trim_start_matches('\u{FEFF}')).unwrap_or_else(|error| {
        eprintln!("{name} is not valid json: {error}");
        Value::Null
    })
}

/// TOML 也换成 JSON 的值，下面只用一种取法。
fn toml(look: &Look, name: &str) -> Value {
    let text = look.text(name).unwrap_or_default();
    toml::from_str(&text).unwrap_or_else(|error| {
        eprintln!("{name} is not valid toml: {error}");
        Value::Null
    })
}

fn known(
    list: &[(&'static str, &'static str)],
    has: impl Fn(&str) -> bool,
) -> Option<&'static str> {
    list.iter()
        .find(|(name, _)| has(name))
        .map(|(_, framework)| *framework)
}

fn cargo(look: &Look, list: &Listing) -> About {
    let root = toml(look, "Cargo.toml");
    // 单仓多包时最外面没有 `package`，共用的写在 `workspace.package`。
    let get = |key: &str| {
        text(root.pointer(&format!("/package/{key}")))
            .or_else(|| text(root.pointer(&format!("/workspace/package/{key}"))))
    };
    let depends = |name: &str| {
        ["/dependencies", "/workspace/dependencies"]
            .iter()
            .any(|table| {
                root.pointer(table)
                    .is_some_and(|table| table.get(name).is_some())
            })
    };
    let tauri = list.folder("src-tauri").map(|_| "Tauri");
    About {
        name: get("name"),
        summary: get("description"),
        version: get("version"),
        license: get("license"),
        homepage: get("repository").or_else(|| get("homepage")),
        framework: tauri.or_else(|| known(&RUST, depends)),
        packager: Some("Cargo"),
    }
}

fn node(look: &Look, list: &Listing) -> About {
    let root = json(look, "package.json");
    let depends = |name: &str| {
        ["dependencies", "devDependencies", "peerDependencies"]
            .iter()
            .any(|table| {
                root.get(table)
                    .is_some_and(|table| table.get(name).is_some())
            })
    };
    let locks = [
        ("pnpm-lock.yaml", "pnpm"),
        ("yarn.lock", "Yarn"),
        ("bun.lockb", "Bun"),
        ("bun.lock", "Bun"),
        ("package-lock.json", "npm"),
    ];
    let stated = text(root.get("packageManager")).and_then(|name| {
        let names = [
            ("pnpm@", "pnpm"),
            ("yarn@", "Yarn"),
            ("bun@", "Bun"),
            ("npm@", "npm"),
        ];
        names
            .iter()
            .find(|(start, _)| name.starts_with(start))
            .map(|(_, name)| *name)
    });
    let lock = locks.iter().find(|(file, _)| list.file(file).is_some());
    let page = text(root.get("repository")).or_else(|| text(root.pointer("/repository/url")));
    let page = page.map(|url| {
        url.trim_start_matches("git+")
            .trim_end_matches(".git")
            .to_string()
    });
    let page = page.filter(|url| url.starts_with("http"));
    let tauri = list.folder("src-tauri").map(|_| "Tauri");
    About {
        // `@组织/包` 只要后一段。
        name: text(root.get("name"))
            .map(|name| name.rsplit('/').next().unwrap_or(&name).to_string()),
        summary: text(root.get("description")),
        version: text(root.get("version")).filter(|version| version != "0.0.0"),
        license: text(root.get("license")).filter(|name| !name.eq_ignore_ascii_case("unlicensed")),
        homepage: page.or_else(|| text(root.get("homepage"))),
        framework: tauri.or_else(|| known(&NODE, depends)),
        packager: stated.or(lock.map(|(_, name)| *name)).or(Some("npm")),
    }
}

fn python(look: &Look, list: &Listing) -> About {
    let root = if list.file("pyproject.toml").is_some() {
        toml(look, "pyproject.toml")
    } else {
        Value::Null
    };
    let get = |key: &str| {
        text(root.pointer(&format!("/project/{key}")))
            .or_else(|| text(root.pointer(&format!("/tool/poetry/{key}"))))
    };
    let setup = look
        .text("setup.py")
        .or_else(|| look.text("setup.cfg"))
        .unwrap_or_default();
    // 不执行它，只找写成字面量的参数。
    static ARGUMENT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?m)^\s*(name|version|description|license|url)\s*=\s*(?:["']([^"'\n]+)["']|([^"'\s,(][^,\n(]*))\s*,?\s*$"#)
            .expect("pattern")
    });
    let argument = |wanted: &str| {
        let found = ARGUMENT
            .captures_iter(&setup)
            .find(|found| &found[1] == wanted)?;
        // 没有引号的只在 setup.cfg 里是字面量。
        let plain = || found.get(3).filter(|_| list.file("setup.py").is_none());
        Some(one_line(found.get(2).or_else(plain)?.as_str()))
    };
    let needs = format!(
        "{}\n{}\n{}\n{}",
        root.pointer("/project/dependencies")
            .map(Value::to_string)
            .unwrap_or_default(),
        root.pointer("/tool/poetry/dependencies")
            .map(Value::to_string)
            .unwrap_or_default(),
        look.text("requirements.txt").unwrap_or_default(),
        look.text("Pipfile").unwrap_or_default(),
    )
    .to_lowercase();
    let depends = |name: &str| {
        needs
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_')
            .any(|word| word == name)
    };
    let has = |name: &str| list.file(name).is_some();
    let packager = if has("uv.lock") {
        "uv"
    } else if has("poetry.lock") || root.pointer("/tool/poetry").is_some() {
        "Poetry"
    } else if has("pdm.lock") {
        "PDM"
    } else if has("Pipfile") {
        "Pipenv"
    } else {
        "pip"
    };
    About {
        name: get("name").or_else(|| argument("name")),
        summary: get("description").or_else(|| argument("description")),
        version: get("version").or_else(|| argument("version")),
        license: get("license")
            .or_else(|| text(root.pointer("/project/license/text")))
            .or_else(|| argument("license")),
        homepage: [
            "repository",
            "Repository",
            "homepage",
            "Homepage",
            "source",
            "Source",
        ]
        .iter()
        .find_map(|key| text(root.pointer(&format!("/project/urls/{key}"))))
        .or_else(|| get("repository"))
        .or_else(|| argument("url")),
        framework: if has("manage.py") {
            Some("Django")
        } else {
            known(&PYTHON, depends)
        },
        packager: Some(packager),
    }
}

fn go(look: &Look) -> About {
    let file = look.text("go.mod").unwrap_or_default();
    let module = file
        .lines()
        .find_map(|line| line.trim().strip_prefix("module "));
    let module = module.map(|name| name.trim().trim_matches('"'));
    // 末尾的 `/v2` 是大版本。
    let name = module.and_then(|module| {
        let version = |part: &&str| part.starts_with('v') && part[1..].parse::<u32>().is_ok();
        module.rsplit('/').find(|part| !version(part))
    });
    let hosted = module.filter(|name| {
        ["github.com/", "gitlab.com/", "gitee.com/"]
            .iter()
            .any(|host| name.starts_with(host))
    });
    About {
        name: name.map(String::from),
        homepage: hosted.map(|name| format!("https://{name}")),
        framework: known(&GO, |name| file.contains(name)),
        packager: Some("Go Modules"),
        ..About::default()
    }
}

fn maven(look: &Look) -> About {
    let file = look.text("pom.xml").unwrap_or_default();
    let document = roxmltree::Document::parse(&file);
    let get = |name: &str| {
        let root = document.as_ref().ok()?.root_element();
        let node = root
            .children()
            .find(|node| node.tag_name().name() == name)?;
        let text = one_line(node.text()?);
        (!text.is_empty() && !text.contains("${")).then_some(text)
    };
    About {
        name: get("name").or_else(|| get("artifactId")),
        summary: get("description"),
        version: get("version"),
        homepage: get("url"),
        framework: file
            .contains("org.springframework.boot")
            .then_some("Spring Boot"),
        packager: Some("Maven"),
        ..About::default()
    }
}

fn gradle(look: &Look) -> About {
    static NAME: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"rootProject\.name\s*=\s*["']([^"']+)["']"#).expect("pattern")
    });
    let read = |name: &str| look.text(name).unwrap_or_default();
    let settings = read("settings.gradle") + &read("settings.gradle.kts");
    let build = read("build.gradle") + &read("build.gradle.kts");
    let framework = if build.contains("org.springframework.boot") {
        Some("Spring Boot")
    } else if build.contains("fabric-loom") {
        Some("Fabric")
    } else if build.contains("net.minecraftforge") || build.contains("net.neoforged") {
        Some("Forge")
    } else if build.contains("com.android")
        || look.file("app/src/main/AndroidManifest.xml").is_some()
    {
        Some("Android")
    } else {
        None
    };
    About {
        name: NAME.captures(&settings).map(|found| one_line(&found[1])),
        framework,
        packager: Some("Gradle"),
        ..About::default()
    }
}

fn composer(look: &Look) -> About {
    let root = json(look, "composer.json");
    let depends = |name: &str| {
        root.get("require")
            .is_some_and(|table| table.get(name).is_some())
    };
    About {
        name: text(root.get("name"))
            .map(|name| name.rsplit('/').next().unwrap_or(&name).to_string()),
        summary: text(root.get("description")),
        version: text(root.get("version")),
        license: text(root.get("license")),
        homepage: text(root.get("homepage")),
        framework: known(&PHP, depends),
        packager: Some("Composer"),
    }
}

/// 只认最外层的 `键: 值`，不为几项文字带上整个 YAML 解析器。
fn yaml(file: &str, wanted: &str) -> Option<String> {
    let line = file
        .lines()
        .find_map(|line| line.strip_prefix(wanted)?.strip_prefix(':'))?;
    let value = one_line(line.split(" #").next()?.trim().trim_matches(['"', '\'']));
    (!value.is_empty() && !value.starts_with(['>', '|'])).then_some(value)
}

fn pub_dev(look: &Look) -> About {
    let file = look.text("pubspec.yaml").unwrap_or_default();
    let flutter = file.contains("sdk: flutter");
    About {
        name: yaml(&file, "name"),
        summary: yaml(&file, "description").filter(|text| text != "A new Flutter project."),
        version: yaml(&file, "version"),
        homepage: yaml(&file, "repository").or_else(|| yaml(&file, "homepage")),
        framework: flutter.then_some("Flutter"),
        packager: Some("Pub"),
        ..About::default()
    }
}

fn ruby(look: &Look) -> About {
    let file = look.text("Gemfile").unwrap_or_default();
    let has =
        |name: &str| file.contains(&format!("\"{name}\"")) || file.contains(&format!("'{name}'"));
    let framework = [
        ("rails", "Ruby on Rails"),
        ("jekyll", "Jekyll"),
        ("sinatra", "Sinatra"),
    ];
    About {
        framework: known(&framework, has),
        packager: Some("Bundler"),
        ..About::default()
    }
}

fn cmake(look: &Look) -> About {
    static PROJECT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?im)^\s*project\s*\(\s*"?([^\s")$]+)"?"#).expect("pattern")
    });
    static QT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)find_package\s*\(\s*Qt[56]?\b").expect("pattern"));
    let file = look.text("CMakeLists.txt").unwrap_or_default();
    About {
        name: PROJECT.captures(&file).map(|found| found[1].to_string()),
        framework: QT.is_match(&file).then_some("Qt"),
        packager: look.file("vcpkg.json").map(|_| "vcpkg").or_else(|| {
            let conan = look
                .file("conanfile.txt")
                .or_else(|| look.file("conanfile.py"));
            conan.map(|_| "Conan")
        }),
        ..About::default()
    }
}

fn dotnet(look: &Look, list: &Listing) -> About {
    let solution = list.with("sln").next().or_else(|| list.with("slnx").next());
    let project = ["csproj", "fsproj", "vbproj"]
        .iter()
        .find_map(|kind| list.with(kind).next());
    let Some(first) = solution.or(project).or_else(|| list.with("vcxproj").next()) else {
        return About::default();
    };
    // 解决方案里的项目常放在同名的文件夹里。
    let inner = || {
        list.folders
            .iter()
            .filter(|name| !name.starts_with('.'))
            .take(30)
            .find_map(|name| {
                let list = look.list(name)?;
                let file = list.files.iter().find(|name| extension(name) == "csproj")?;
                Some(crate::folder::look::join(name, file))
            })
    };
    let file = project.map(String::from).or_else(inner);
    let text = file
        .as_deref()
        .and_then(|name| look.text(name))
        .unwrap_or_default();
    let framework = [
        ("<UseWPF>true", "WPF"),
        ("<UseMaui>true", "MAUI"),
        ("<UseWinUI>true", "WinUI"),
        ("<UseWindowsForms>true", "Windows Forms"),
        ("Include=\"Avalonia\"", "Avalonia"),
        ("Microsoft.NET.Sdk.BlazorWebAssembly", "Blazor"),
        ("Microsoft.NET.Sdk.Web", "ASP.NET Core"),
    ];
    About {
        name: Some(stem(first).to_string()),
        framework: known(&framework, |sign| text.contains(sign)),
        packager: file.map(|_| "NuGet"),
        ..About::default()
    }
}

fn unity(look: &Look) -> About {
    let settings = look
        .text("ProjectSettings/ProjectSettings.asset")
        .unwrap_or_default();
    let get = |key: &str| {
        let line = settings
            .lines()
            .find_map(|line| line.trim().strip_prefix(key)?.strip_prefix(": "))?;
        Some(one_line(line)).filter(|text| !text.is_empty())
    };
    About {
        name: get("productName"),
        version: get("bundleVersion"),
        framework: Some("Unity"),
        ..About::default()
    }
}

fn unreal(look: &Look, name: &str) -> About {
    About {
        name: Some(stem(name).to_string()),
        summary: text(json(look, name).get("Description")),
        framework: Some("Unreal Engine"),
        ..About::default()
    }
}

fn godot(look: &Look) -> About {
    let file = look.text("project.godot").unwrap_or_default();
    let get = |key: &str| {
        let line = file
            .lines()
            .find_map(|line| line.strip_prefix(key)?.strip_prefix('='))?;
        Some(one_line(line.trim().trim_matches('"'))).filter(|text| !text.is_empty())
    };
    About {
        name: get("config/name"),
        summary: get("config/description"),
        version: get("config/version"),
        framework: Some("Godot"),
        ..About::default()
    }
}
