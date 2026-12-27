//! 交出去的文件叫什么：去掉 Windows 不收的写法、按次序编号、重名时加数字。

/// 主流文件系统一个名字最多 255 个单位（NTFS 数 UTF-16，ext4 数字节），留出加数字的位置。
const LONGEST: usize = 240;

/// 拆开的名字，扩展名带点；没有扩展名时为空。
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Name {
    pub(super) stem: String,
    pub(super) extension: String,
}

impl Name {
    /// 从文件名来。
    pub(super) fn file(name: &str) -> Self {
        let at = name.rfind('.').filter(|at| *at > 0);
        let (stem, extension) = name.split_at(at.unwrap_or(name.len()));
        Self::of(stem, extension)
    }

    /// 文件夹的名字，点后面不算扩展名。
    pub(super) fn folder(name: &str) -> Self {
        Self::of(name, "")
    }

    fn of(stem: &str, extension: &str) -> Self {
        Self {
            stem: stem.to_string(),
            extension: extension.to_string(),
        }
    }

    pub(super) fn with_extension(mut self, extension: &str) -> Self {
        self.extension = format!(".{extension}");
        self
    }

    /// 第几次试的写法：先是原名，有了就 `a (2).png`、`a (3).png`。
    pub(super) fn attempt(&self, number: usize) -> String {
        let tail = match number {
            0 | 1 => String::new(),
            number => format!(" ({number})"),
        };
        let extension = safe(&self.extension);
        // 扩展名长得不像话时也当名字截。
        let extension = extension.trim_end_matches(['.', ' ']);
        let (stem, extension) = match extension.len() > 32 {
            true => (format!("{}{extension}", self.stem), ""),
            false => (self.stem.clone(), extension),
        };
        let stem = shorten(&safe(&stem), LONGEST - extension.len() - tail.len());
        // 末尾的点和空格 Windows 会悄悄去掉；后面还跟着东西时照留。
        let bare = tail.is_empty() && extension.is_empty();
        let stem = if bare {
            stem.trim_end_matches(['.', ' '])
        } else {
            &stem
        };
        let stem = match stem.trim_matches([' ', '.']).is_empty() {
            true => "未命名",
            false => stem,
        };
        // `CON.txt` 和 `CON` 一样是设备，数第一个点以前的。
        let device = stem.split('.').next().unwrap_or(stem).trim_end();
        let guard = if is_reserved(device) { "_" } else { "" };
        format!("{guard}{stem}{tail}{extension}")
    }
}

/// Windows 不收的字符换成下划线。`/` 也在里面，所以交回的永远只是一段名字，跳不出目标文件夹。
fn safe(text: &str) -> String {
    let kept = |letter: char| !letter.is_control() && !r#"<>:"/\|?*"#.contains(letter);
    text.chars()
        .map(|letter| if kept(letter) { letter } else { '_' })
        .collect()
}

/// 截到最多这么多字节，不切开一个字。
fn shorten(text: &str, longest: usize) -> String {
    let mut end = text.len().min(longest);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_string()
}

fn is_reserved(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    let numbered = |prefix| {
        name.strip_prefix(prefix).is_some_and(|rest| {
            let mut letters = rest.chars();
            matches!(
                (letters.next(), letters.next()),
                (Some('1'..='9' | '¹' | '²' | '³'), None)
            )
        })
    };
    ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&name.as_str())
        || numbered("COM")
        || numbered("LPT")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn written(name: &str) -> String {
        Name::file(name).attempt(1)
    }

    #[test]
    fn names_are_made_safe_and_keep_their_extension() {
        assert_eq!(written("晨雾山谷.png"), "晨雾山谷.png");
        assert_eq!(written(r#"a<b>:"c"/d\e|f?.jpg"#), "a_b___c__d_e_f_.jpg");
        assert_eq!(written("../../外面.png"), ".._.._外面.png");
        assert_eq!(written(".."), "未命名");
        assert_eq!(written("CON"), "_CON");
        assert_eq!(written("com1.tar.gz"), "_com1.tar.gz");
        assert_eq!(written("console.log"), "console.log");
        assert_eq!(written("说明. "), "说明");
        assert_eq!(written(".gitignore"), ".gitignore");
        assert_eq!(Name::folder("第 1 话. ").attempt(1), "第 1 话");
        assert_eq!(
            Name::file("a.heic").with_extension("jpg").attempt(1),
            "a.jpg"
        );
    }

    #[test]
    fn long_names_are_cut_before_the_extension() {
        let name = written(&format!("{}.jpeg", "长".repeat(200)));
        assert!(name.len() <= LONGEST && name.ends_with("长.jpeg"));
        let numbered = Name::file(&format!("{}.png", "a".repeat(300))).attempt(12);
        assert!(numbered.len() <= LONGEST && numbered.ends_with("a (12).png"));
        assert!(written(&format!("a.{}", "b".repeat(300))).len() <= LONGEST);
    }

    #[test]
    fn repeated_names_are_numbered() {
        let name = Name::file("a.b.png");
        assert_eq!(name.attempt(2), "a.b (2).png");
        assert_eq!(Name::folder("a.b").attempt(3), "a.b (3)");
    }
}
