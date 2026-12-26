//! 本机装着哪些代码编辑器，用来打开项目文件夹。
//!
//! 只看固定的安装位置和 `PATH` 里有没有那个程序，不运行任何东西。启动交给 `host_bridge.rs`。

use std::path::{Path, PathBuf};

/// 一个能打开文件夹的编辑器。
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct Editor {
    /// 存进元数据 `entryPoint` 的编号：`editor:vscode`。
    pub id: String,
    pub name: String,
    pub program: String,
    /// 放在文件夹前面的参数。
    pub arguments: Vec<String>,
}

/// 编号、名字、Windows 上相对安装根目录的位置、macOS 的应用名、别的系统上的命令。
type Known = (
    &'static str,
    &'static str,
    &'static [&'static str],
    &'static str,
    &'static [&'static str],
);

/// 认得的编辑器，几个都装着时用排在前面的。
///
/// Windows 上只认真正的 exe：`code` 这类命令是 `.cmd`，要经过 `cmd` 才能运行，文件夹名里的 `&` 会被当成命令。
const KNOWN: [Known; 8] = [
    (
        "vscode",
        "VS Code",
        &[
            "Programs/Microsoft VS Code/Code.exe",
            "Microsoft VS Code/Code.exe",
        ],
        "Visual Studio Code",
        &["code"],
    ),
    (
        "cursor",
        "Cursor",
        &["Programs/cursor/Cursor.exe", "cursor/Cursor.exe"],
        "Cursor",
        &["cursor"],
    ),
    (
        "windsurf",
        "Windsurf",
        &["Programs/Windsurf/Windsurf.exe", "Windsurf/Windsurf.exe"],
        "Windsurf",
        &["windsurf"],
    ),
    (
        "zed",
        "Zed",
        &["Programs/Zed/Zed.exe", "Zed/Zed.exe"],
        "Zed",
        &["zed", "zeditor"],
    ),
    (
        "vscodium",
        "VSCodium",
        &["Programs/VSCodium/VSCodium.exe", "VSCodium/VSCodium.exe"],
        "VSCodium",
        &["codium"],
    ),
    (
        "sublime",
        "Sublime Text",
        &[
            "Sublime Text/sublime_text.exe",
            "Sublime Text 3/sublime_text.exe",
        ],
        "Sublime Text",
        &["subl"],
    ),
    (
        "notepad++",
        "Notepad++",
        &["Notepad++/notepad++.exe"],
        "",
        &[],
    ),
    ("kate", "Kate", &[], "Kate", &["kate"]),
];

/// 装着的编辑器。要读磁盘，在任务线程里叫。
pub(crate) fn installed() -> Vec<Editor> {
    let known = KNOWN.iter();
    let found = known.filter_map(|(id, name, windows, mac, commands)| {
        let (program, arguments) = locate(windows, mac, commands)?;
        Some(Editor {
            id: (*id).into(),
            name: (*name).into(),
            program,
            arguments,
        })
    });
    found.collect()
}

#[cfg(target_os = "windows")]
fn locate(windows: &[&str], _: &str, _: &[&str]) -> Option<(String, Vec<String>)> {
    let roots = ["LOCALAPPDATA", "ProgramFiles", "ProgramFiles(x86)"]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from)
        .collect::<Vec<_>>();
    let program = first_file(&roots, windows)?;
    Some((program.to_string_lossy().into_owned(), Vec::new()))
}

/// macOS 的应用是个文件夹，交给 `open -a` 启动。
#[cfg(target_os = "macos")]
fn locate(_: &[&str], mac: &str, _: &[&str]) -> Option<(String, Vec<String>)> {
    if mac.is_empty() {
        return None;
    }
    let home = std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Applications"));
    let mut roots = std::iter::once(PathBuf::from("/Applications")).chain(home);
    let app = roots
        .map(|root| root.join(format!("{mac}.app")))
        .find(|app| app.is_dir())?;
    let app = app.to_string_lossy().into_owned();
    Some(("/usr/bin/open".into(), vec!["-a".into(), app]))
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn locate(_: &[&str], _: &str, commands: &[&str]) -> Option<(String, Vec<String>)> {
    let path = std::env::var_os("PATH")?;
    let roots = std::env::split_paths(&path).collect::<Vec<_>>();
    let program = first_file(&roots, commands)?;
    Some((program.to_string_lossy().into_owned(), Vec::new()))
}

/// 按 `names` 的次序找第一个存在的文件。
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn first_file(roots: &[PathBuf], names: &[&str]) -> Option<PathBuf> {
    let absolute = |root: &&PathBuf| Path::new(root).is_absolute();
    names.iter().find_map(|name| {
        let mut places = roots.iter().filter(absolute).map(|root| root.join(name));
        places.find(|place| place.is_file())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_real_files_under_absolute_folders_count() {
        let folder = std::env::temp_dir().join(format!("momobako-editors-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("bin/code")).expect("建文件夹");
        std::fs::write(folder.join("bin/zed"), "").expect("写文件");
        let roots = [PathBuf::from("bin"), folder.join("bin")];
        assert_eq!(
            first_file(&roots, &["code", "zed"]),
            Some(folder.join("bin/zed")),
            "同名的文件夹不算"
        );
        assert_eq!(first_file(&roots[..1], &["zed"]), None, "相对位置不认");
        std::fs::remove_dir_all(folder).expect("清理");
    }

    /// 编号存在用户的元数据里，不能重复。
    #[test]
    fn identifiers_are_unique() {
        let ids: std::collections::BTreeSet<_> = KNOWN.iter().map(|known| known.0).collect();
        assert_eq!(ids.len(), KNOWN.len());
        assert!(
            KNOWN
                .iter()
                .all(|known| known.2.iter().all(|exe| exe.ends_with(".exe")))
        );
    }
}
