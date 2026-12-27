//! 文件名规则：什么名字哪个系统都存得下，不行的怎么说、怎么换。
//!
//! 规则按 Windows 定，但不看现在跑在哪个系统上，所以都是纯函数，在哪都能测。用户和外部写明的新名字不合规就拒绝
//! （[`validate_listed_entry_name`]），不是人起的名字换成能用的（[`clean_entry_name`]）；已经在盘上的文件只核对
//! 不会指到别处去（[`validate_new_entry_name`]），不能因为别的系统存不下就动不了。

use super::*;

/// 换过的名字最多这么多字节，比各系统的上限小一点，留给改名用。
const MAX_CLEAN_BYTES: usize = 200;

/// 名字里不能有的字符：路径分隔符、Windows 不收的和控制字符。
pub fn is_forbidden_name_char(ch: char) -> bool {
    matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || ch.is_control()
}

/// Windows 留给设备的名字。只看第一个点前面，`con.txt` 也算。
pub fn is_reserved_device_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default().trim_end();
    let stem = stem.to_uppercase();
    if ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&stem.as_str()) {
        return true;
    }
    let number = stem.strip_prefix("COM").or(stem.strip_prefix("LPT"));
    number.is_some_and(|rest| {
        let mut chars = rest.chars();
        matches!(chars.next(), Some('1'..='9' | '¹' | '²' | '³')) && chars.next().is_none()
    })
}

/// 这个名字为什么有的系统存不下；都存得下时为空。
pub fn entry_name_problem(name: &str) -> Option<String> {
    if let Some(ch) = name.chars().find(|ch| is_forbidden_name_char(*ch)) {
        return Some(match ch.is_control() {
            true => "名称里有换行一类的控制字符，不能用在文件名里。".to_string(),
            false => format!("名称里不能有「{ch}」。"),
        });
    }
    if name.ends_with(['.', ' ']) {
        return Some("名称不能以点或空格结尾。".to_string());
    }
    is_reserved_device_name(name)
        .then(|| format!("「{name}」是 Windows 留给设备的名称，请换个名字。"))
}

/// 名字换成哪个系统都收的：不能用的字符换成下划线，去掉末尾的点和空格，保留名和资源库自己的文件夹名前面加
/// 下划线，太长的截短、留着扩展名。
pub(crate) fn clean_entry_name(name: &str) -> String {
    let replaced = name
        .chars()
        .map(|ch| if is_forbidden_name_char(ch) { '_' } else { ch })
        .collect::<String>();
    let name = replaced.trim_end_matches(['.', ' ']).trim_start();
    let (stem, end) = match name
        .rfind('.')
        .filter(|at| *at > 0 && name.len() - at <= 20)
    {
        Some(at) => name.split_at(at),
        None => (name, ""),
    };
    let mut room = MAX_CLEAN_BYTES.saturating_sub(end.len()).min(stem.len());
    while !stem.is_char_boundary(room) {
        room -= 1;
    }
    let taken =
        name.is_empty() || is_reserved_device_name(name) || is_internal_repository_dir(name);
    let mark = if taken { "_" } else { "" };
    format!("{mark}{}{end}", &stem[..room])
}

/// 比较两个名字是不是同一个文件用的写法。`folds` 是这个系统不分大小写、也不认末尾的点和空格。
pub(super) fn entry_name_key(name: &str, folds: bool) -> String {
    match folds {
        true => name.trim_end_matches(['.', ' ']).to_lowercase(),
        false => name.to_string(),
    }
}

/// 这个系统是不是把只差大小写的名字当成同一个。
pub(super) const NAMES_FOLD: bool = cfg!(any(windows, target_os = "macos"));

/// 相对路径里的一段接到文件夹后面，在 Windows 上会不会指到别处：盘符、数据流，或者去掉末尾的点和空格就没了的。
pub(super) fn leaves_folder_on_windows(part: &str) -> bool {
    part.contains(':') || part.trim_end_matches(['.', ' ']).is_empty()
}

/// 核对相对路径的一段不会指到别处。只在 Windows 上有这样的写法，别的系统上它们是平常的名字。
pub(super) fn check_path_part(part: &str) -> Result<(), String> {
    if cfg!(windows) && leaves_folder_on_windows(part) {
        return Err(format!("path part leads outside its folder: {part}"));
    }
    Ok(())
}

/// 只核对一个名字不会指到别处，用在已经在盘上的文件上：别的系统存不下的名字在这里照样放行。
pub(super) fn validate_new_entry_name(name: &str) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("name cannot be empty".to_string());
    }
    if trimmed.contains(['/', '\\']) {
        return Err("name cannot contain path separators".to_string());
    }
    if trimmed == "." || trimmed == ".." {
        return Err("invalid entry name".to_string());
    }
    check_path_part(trimmed)?;
    if is_internal_repository_dir(trimmed) {
        return Err("internal repository directory is reserved".to_string());
    }
    Ok(trimmed.to_string())
}

/// 新起的名字：用户、插件或外部程序写明的。哪个系统存不下、起了就从库里消失的，在这里就说清楚。
pub(super) fn validate_listed_entry_name(name: &str) -> Result<String, String> {
    let name = validate_new_entry_name(name)?;
    if let Some(problem) = entry_name_problem(&name) {
        return Err(problem);
    }
    if is_unlisted_name(&name) {
        return Err(format!("「{name}」不收进资源库，请换个名字。"));
    }
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_some_system_cannot_store_is_refused_with_the_reason() {
        for (name, said) in [
            ("C:evil.txt", "「:」"),
            ("a.txt:stream", "「:」"),
            ("a?.txt", "「?」"),
            ("a\tb", "控制字符"),
            ("a.", "结尾"),
            ("con", "设备"),
            ("Com1.tar.gz", "设备"),
            ("lpt³", "设备"),
        ] {
            let error = validate_listed_entry_name(name).expect_err(name);
            assert!(error.contains(said), "{name}: {error}");
        }
        for name in [
            "图 1.png",
            "com10",
            "com0.txt",
            "console",
            ".gitignore",
            "a..b",
        ] {
            assert_eq!(validate_listed_entry_name(name).as_deref(), Ok(name));
        }
    }

    /// 换过的名字自己要过得了上面那一关，换两次和换一次一样。
    #[test]
    fn a_cleaned_name_is_always_accepted() {
        let long = format!("{}.png", "长".repeat(200));
        for (name, cleaned) in [
            ("C:evil.txt", "C_evil.txt"),
            ("photo.jpg:large", "photo.jpg_large"),
            ("a/b\\c", "a_b_c"),
            ("a. . ", "a"),
            ("...", "_"),
            ("", "_"),
            ("nul.txt", "_nul.txt"),
            (".momo", "_.momo"),
            ("好 名字.png", "好 名字.png"),
            (&long, &format!("{}.png", "长".repeat(65))),
        ] {
            assert_eq!(clean_entry_name(name), cleaned);
            assert_eq!(validate_listed_entry_name(cleaned).as_deref(), Ok(cleaned));
            assert_eq!(clean_entry_name(cleaned), cleaned);
        }
    }

    #[test]
    fn a_path_part_that_leaves_its_folder_on_windows_is_seen_everywhere() {
        for part in ["C:", "C:evil", "a.txt:x", "..", ".. ", "...", ". ."] {
            assert!(leaves_folder_on_windows(part), "{part}");
        }
        for part in ["a", ".a", "a.", "..a", "图"] {
            assert!(!leaves_folder_on_windows(part), "{part}");
        }
        assert_eq!(entry_name_key("A.PNG. ", true), "a.png");
        assert_eq!(entry_name_key("A.PNG", false), "A.PNG");
    }

    /// 旧文件在本来就合法的系统上照样读得到、动得了。
    #[cfg(unix)]
    #[test]
    fn a_name_already_on_disk_still_resolves() {
        let root = Path::new("/library");
        for name in ["10:30.txt", "what?.png", "con", "a."] {
            assert_eq!(validate_new_entry_name(name).as_deref(), Ok(name));
            let path = resolve_repository_relative_path(root, &format!("a/{name}"));
            assert_eq!(path, Ok(root.join("a").join(name)));
        }
    }
}
