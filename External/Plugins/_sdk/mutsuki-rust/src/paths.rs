//! 相对路径逐段接到文件夹后面时的核对，插件和宿主用同一条规则（宿主的在 `repository/entry_names.rs`）。

/// 这一段在 Windows 上会不会指到文件夹外面：盘符、数据流，或者去掉末尾的点和空格就没了的。规则不看现在是什么
/// 系统，在哪都能测。
pub fn leaves_folder_on_windows(part: &str) -> bool {
    part.contains(':') || part.trim_end_matches(['.', ' ']).is_empty()
}

/// 核对一段可以接到文件夹后面：不是空的、没有分隔符、不是上级目录。`windows` 时再按 Windows 的写法看一遍，
/// 别的系统上带冒号的是平常的名字。
pub fn check_path_part(part: &str, windows: bool) -> Result<(), String> {
    let leaves = part.is_empty()
        || part == "."
        || part == ".."
        || part.contains(['/', '\\'])
        || (windows && leaves_folder_on_windows(part));
    match leaves {
        true => Err(format!("invalid path part: {part}")),
        false => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_part_that_leaves_its_folder_is_refused() {
        for part in ["", ".", "..", "a/b", "a\\b"] {
            assert!(check_path_part(part, false).is_err(), "{part}");
        }
        for part in ["C:", "C:evil", "a.txt:x", "...", ".. "] {
            assert!(check_path_part(part, true).is_err(), "{part}");
        }
        for part in ["a:b", "a?", "a."] {
            assert!(check_path_part(part, false).is_ok(), "{part}");
        }
        assert!(check_path_part("图 1.png", true).is_ok());
    }
}
