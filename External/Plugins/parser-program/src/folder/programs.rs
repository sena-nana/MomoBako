//! 一个文件夹里的几个程序，哪个是主要的，哪些不该让人去点。

use std::sync::LazyLock;

use momobako_mutsuki_plugin_sdk::disk;
use regex::Regex;

use super::look::{extension, stem, Listing, Look};
use crate::naming::{key, read_folder_name};

/// 不是给人启动的：卸载、崩溃上报、运行库安装包、内嵌浏览器的子进程。
static NEVER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)^(?:unins\d*|.*uninst(?:all(?:er)?)?.*|.*卸载.*|.*crash.*|.*bug_?report.*|.*error_?report.*|senddmp|",
        r"vc_?redist.*|vcredist.*|dxsetup|dxwebsetup|directx.*|dotnet.*|ndp\d.*|oalinst|physx.*|xnafx.*|",
        r"ue4?prereq.*|qtwebengineprocess|cefsharp\..*|.*cefsub.*|.*subprocess|notification_helper|elevate.*|",
        r"createdump|steamerrorreporter|dowser|zsync(?:make)?|zfgamebrowser.*|languagepack.*|redist.*)$",
    ))
    .expect("pattern")
});
/// 附带的小工具：能点，但不是主程序。
static MINOR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)(?:^|[\s_\-.])(?:config|configure|configuration|settings?|setup|install(?:er)?|updater?|update|patch(?:er)?|",
        r"helper|tool|editor|server|console|cli|debug|test|register|activate|repair|benchmark)$|",
        r"(?:config|setting|updater|update|patcher|launcherhelper|service|helper)$|设置|設定|配置|更新|补丁|修复|注册",
    ))
    .expect("pattern")
});

pub fn never(name: &str) -> bool {
    NEVER.is_match(stem(name))
}

pub fn minor(name: &str) -> bool {
    MINOR.is_match(stem(name))
}

/// Windows 的程序，去掉不是给人启动的。
pub fn windows(list: &Listing) -> Vec<String> {
    let names = list.with("exe").filter(|name| !never(name));
    names.map(String::from).collect()
}

/// Linux 的程序，只认写明了架构的扩展名和启动脚本。
pub fn linux(list: &Listing) -> Vec<String> {
    let wanted = |name: &&String| ["x86_64", "x86", "arm64"].contains(&extension(name).as_str());
    list.files.iter().filter(wanted).cloned().collect()
}

/// 名字是不是一回事：一个是另一个的开头，太短的不比。
pub fn related(a: &str, b: &str) -> bool {
    let (a, b) = (key(a), key(b));
    let (short, long) = if a.len() < b.len() { (a, b) } else { (b, a) };
    short.chars().count() >= 3 && long.starts_with(&short)
}

/// 按像主程序的程度排。依次看：是不是附带的工具，和文件夹同名，名字沾边，叫 game 或 start，文件大的在前。
///
/// 名字的线索排在大小前面：往文件夹里放新程序时主程序不容易换。
pub fn ranked(look: &Look, folder: &str, names: &[String]) -> Vec<String> {
    let title = read_folder_name(&look.name()).title;
    let mut names: Vec<_> = names
        .iter()
        .map(|name| {
            let own = stem(name);
            let inner = super::look::join(folder, name);
            let size = disk::metadata(look.path(&inner)).map_or(0, |info| info.len());
            let plain = [
                "game",
                "start",
                "play",
                "run",
                "main",
                "launcher",
                "启动游戏",
                "开始游戏",
            ];
            let rank = (
                minor(name),
                key(own) != key(&title),
                !related(own, &title),
                !plain.contains(&own.to_lowercase().as_str()),
                std::cmp::Reverse(size),
            );
            (rank, inner)
        })
        .collect();
    names.sort();
    names.into_iter().map(|(_, name)| name).collect()
}
