//! 转换用的路径规则。插件在挑选转换器之前核对一次，辅助进程收到请求后再核对一次。

use std::fs;
use std::path::{Component, Path, PathBuf};

/// 源文件必须是 `root`（文档所在的资源库）里真实存在的文件，写成绝对路径。
///
/// 算法：先只看写法，写着别的网络共享就停下，不去访问它；再解析成真实路径核对一次，映射的盘符也算在内。库里的链接
/// 指到本机别处的照样算库里的，指到别的共享的不算。
pub fn check_source(path: &Path, root: &Path) -> Result<(), String> {
    let shown = path.display();
    if !path.is_absolute() || has_parent(path) {
        return Err(format!("源文件不是完整的绝对路径：{shown}"));
    }
    let outside = || format!("源文件不在这个资源库里：{shown}");
    let written = path.starts_with(root) || (cfg!(windows) && written_under(path, root));
    if is_remote(path) && !written {
        return Err(outside());
    }
    let real = fs::canonicalize(path).map_err(|error| format!("源文件打不开：{shown}：{error}"))?;
    if !real.is_file() {
        return Err(format!("源文件不是文件：{shown}"));
    }
    let real_root =
        fs::canonicalize(root).map_err(|error| format!("资源库打不开：{shown}：{error}"))?;
    if real.starts_with(real_root) || (written && !is_remote(&real)) {
        return Ok(());
    }
    Err(outside())
}

/// PDF 要写到的位置：`output_dir` 解析后必须在 `root` 里面，目标文件不能已经存在。
pub fn check_output(output_dir: &Path, root: &Path, source: &Path) -> Result<PathBuf, String> {
    let shown = output_dir.display();
    if !output_dir.is_absolute() || has_parent(output_dir) {
        return Err(format!("输出目录不是完整的绝对路径：{shown}"));
    }
    let resolve = |path: &Path| {
        fs::canonicalize(path).map_err(|error| format!("输出目录打不开：{shown}：{error}"))
    };
    let (real, real_root) = (resolve(output_dir)?, resolve(root)?);
    if !real.is_dir() || real == real_root || !real.starts_with(&real_root) {
        return Err(format!("输出目录不在插件的目录里：{shown}"));
    }
    let target = output_dir.join(pdf_name(source)?);
    match fs::symlink_metadata(&target) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(target),
        Err(error) => Err(format!("输出文件查不了：{}：{error}", target.display())),
        Ok(_) => Err(format!("输出文件已经存在：{}", target.display())),
    }
}

/// LibreOffice 给转换结果起的名字：源文件名换成 `.pdf`。
pub fn pdf_name(source: &Path) -> Result<String, String> {
    let stem = source
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .filter(|stem| !stem.is_empty())
        .ok_or_else(|| format!("源文件没有名字：{}", source.display()))?;
    Ok(format!("{stem}.pdf"))
}

fn has_parent(path: &Path) -> bool {
    path.components().any(|part| part == Component::ParentDir)
}

/// 路径指向网络共享或设备。只有 Windows 能从写法上看出来。
fn is_remote(path: &Path) -> bool {
    cfg!(windows) && is_remote_text(&path.to_string_lossy())
}

/// `\\服务器\共享`、`\\?\UNC\…`、`\\.\设备` 都不在本机盘上；`C:\…` 和 `\\?\C:\…` 在。
fn is_remote_text(path: &str) -> bool {
    let path = path.replace('/', "\\");
    let Some(rest) = path.strip_prefix(r"\\") else {
        return false;
    };
    let drive = rest.strip_prefix(r"?\").map(str::as_bytes);
    !drive.is_some_and(|drive| {
        drive.first().is_some_and(u8::is_ascii_alphabetic) && drive.get(1) == Some(&b':')
    })
}

/// 只按写法比较，不访问磁盘；Windows 的路径不分大小写和斜杠方向。
fn written_under(path: &Path, root: &Path) -> bool {
    let plain = |path: &Path| {
        let text = path.to_string_lossy().replace('/', "\\").to_lowercase();
        text.trim_end_matches('\\').to_string()
    };
    plain(path)
        .strip_prefix(&plain(root))
        .is_some_and(|rest| rest.starts_with('\\'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("office-paths-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("out/one")).unwrap();
        fs::create_dir_all(root.join("elsewhere")).unwrap();
        fs::write(root.join("a.docx"), "a").unwrap();
        root
    }

    #[test]
    fn network_and_device_paths_are_recognised() {
        for path in [
            r"\\server\share\a.docx",
            "//server/share/a.docx",
            r"\\?\UNC\server\share\a.docx",
            r"\\.\pipe\a",
            r"\\?\Volume{1}\a.docx",
        ] {
            assert!(is_remote_text(path), "{path}");
        }
        for path in [r"C:\repo\a.docx", r"\\?\C:\repo\a.docx", "D:/a.docx"] {
            assert!(!is_remote_text(path), "{path}");
        }
        let share = Path::new(r"\\Server\Share\repo");
        assert!(written_under(
            Path::new(r"\\server/share\REPO\a.docx"),
            share
        ));
        assert!(!written_under(
            Path::new(r"\\server\share\repo2\a.docx"),
            share
        ));
        assert!(!written_under(share, share));
    }

    #[test]
    fn sources_must_be_existing_files_in_the_library() {
        let root = workspace("source");
        fs::write(root.join("elsewhere/b.docx"), "b").unwrap();
        let library = root.join("out");
        fs::write(library.join("a.docx"), "a").unwrap();
        let check = |path: &Path| check_source(path, &library);
        assert!(check(&library.join("a.docx")).is_ok());
        assert!(check(Path::new("a.docx")).is_err());
        assert!(check(&library.join("one/../a.docx")).is_err());
        assert!(check(&library.join("missing.docx")).is_err());
        assert!(check(&library.join("one")).is_err());
        assert!(check(&root.join("a.docx")).is_err());
        assert!(check(&root.join("elsewhere/b.docx")).is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.join("elsewhere"), library.join("link")).unwrap();
            assert!(check(&library.join("link/b.docx")).is_ok());
            std::os::unix::fs::symlink(&library, root.join("other-name")).unwrap();
            assert!(check(&root.join("other-name/a.docx")).is_ok());
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn output_stays_inside_the_plugin_directory() {
        let root = workspace("output");
        let out = root.join("out");
        let source = root.join("a.docx");
        let check = |dir: &Path| check_output(dir, &out, &source);
        assert_eq!(check(&out.join("one")).unwrap(), out.join("one/a.pdf"));
        assert!(check(&out).is_err());
        assert!(check(&root.join("elsewhere")).is_err());
        assert!(check(&out.join("one/../../elsewhere")).is_err());
        assert!(check(Path::new("out/one")).is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.join("elsewhere"), out.join("link")).unwrap();
            assert!(check(&out.join("link")).is_err());
            std::os::unix::fs::symlink(&source, out.join("one/a.pdf")).unwrap();
            assert!(check(&out.join("one")).is_err());
        }
        fs::remove_dir_all(root).unwrap();
    }
}
