//! 压缩包里的路径：`包.zip//文件夹/文件`，套着的包再接一段 `//`，`包.zip//` 是包的最外层。

/// 在包里：带 `//`。
pub(crate) fn is_inside(path: &str) -> bool {
    path.contains("//")
}

/// 最外面那个包在资源库里的路径。
pub(crate) fn outer(path: &str) -> &str {
    path.split_once("//").map_or(path, |(outer, _)| outer)
}

/// 离得最近的那个包，不带最后的 `//`；包里的位置，最外层是空的。
pub(super) fn split(path: &str) -> Option<(&str, &str)> {
    path.rsplit_once("//")
}

/// 上一级：包里的上级文件夹；在包的最外层时是套着它的那个包里的文件夹，没有套着时是包所在的文件夹。
pub(super) fn above(path: &str) -> String {
    let Some((archive, inside)) = split(path) else {
        return folder(path).to_string();
    };
    if !inside.is_empty() {
        return format!("{archive}//{}", folder(inside));
    }
    match split(archive) {
        Some((outer, place)) => format!("{outer}//{}", folder(place)),
        None => folder(archive).to_string(),
    }
}

/// 路径所在的文件夹，在最上层时是空的。
pub(super) fn folder(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(folder, _)| folder)
}

/// 路径的最后一段。
pub(super) fn leaf(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// 包的名字：文件名去掉格式的后缀，`素材.tar.gz` 和分卷的 `素材.7z.001` 去掉两段。
pub(super) fn archive_name(path: &str) -> &str {
    let name = leaf(path);
    let Some((stem, last)) = name.rsplit_once('.').filter(|(stem, _)| !stem.is_empty()) else {
        return name;
    };
    let doubled = |second: &str| {
        let volume = last.bytes().all(|byte| byte.is_ascii_digit());
        let part = second.to_ascii_lowercase();
        second.eq_ignore_ascii_case("tar")
            || volume && matches!(part.as_str(), "7z" | "zip" | "rar")
            || part
                .strip_prefix("part")
                .is_some_and(|number| number.parse::<u32>().is_ok())
    };
    match stem.rsplit_once('.').filter(|(stem, _)| !stem.is_empty()) {
        Some((shorter, second)) if doubled(second) => shorter,
        _ => stem,
    }
}

/// 包里的一个文件在哪：「在 海雾素材包 的 贴图 里」。不在包里时为 `None`。
pub(crate) fn whereabouts(path: &str) -> Option<String> {
    let (archive, inside) = split(path)?;
    let (name, folder) = (archive_name(archive), folder(inside));
    Some(if folder.is_empty() {
        format!("在 {name} 里")
    } else {
        format!("在 {name} 的 {} 里", folder.replace('/', " / "))
    })
}

/// 标题里的一级：写什么，点了去哪。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Step {
    pub label: String,
    pub target: String,
}

/// 从最外面的包到现在的文件夹，一级一级。
pub(crate) fn steps(path: &str) -> Vec<Step> {
    let mut parts = path.split("//");
    let mut archive = parts.next().unwrap_or_default().to_string();
    let mut steps = Vec::new();
    let mut parts = parts.peekable();
    while let Some(inside) = parts.next() {
        steps.push(Step {
            label: archive_name(&archive).to_string(),
            target: format!("{archive}//"),
        });
        // 后面还有一段时，这一段的最后一级是套着的包，由下一轮写。
        let folders = if parts.peek().is_some() {
            folder(inside)
        } else {
            inside
        };
        let mut at = String::new();
        for name in folders.split('/').filter(|name| !name.is_empty()) {
            if !at.is_empty() {
                at.push('/');
            }
            at.push_str(name);
            steps.push(Step {
                label: name.to_string(),
                target: format!("{archive}//{at}"),
            });
        }
        archive = format!("{archive}//{inside}");
    }
    steps
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn going_up_leaves_folders_then_archives() {
        assert_eq!(above("企划/包.zip//图/海"), "企划/包.zip//图");
        assert_eq!(above("企划/包.zip//图"), "企划/包.zip//");
        assert_eq!(above("企划/包.zip//"), "企划");
        assert_eq!(above("包.zip//"), "");
        assert_eq!(above("包.zip//图/里.7z//"), "包.zip//图");
        assert_eq!(above("包.zip//里.7z//"), "包.zip//");
    }

    #[test]
    fn steps_name_every_archive_and_folder() {
        let written = |path: &str| {
            steps(path)
                .into_iter()
                .map(|step| (step.label, step.target))
                .collect::<Vec<_>>()
        };
        let pair = |label: &str, target: &str| (label.to_string(), target.to_string());
        assert_eq!(written("企划/包.zip//"), [pair("包", "企划/包.zip//")]);
        assert_eq!(
            written("包.zip//图/里.7z//线稿"),
            [
                pair("包", "包.zip//"),
                pair("图", "包.zip//图"),
                pair("里", "包.zip//图/里.7z//"),
                pair("线稿", "包.zip//图/里.7z//线稿"),
            ]
        );
    }

    #[test]
    fn archive_names_drop_the_format() {
        for (path, name) in [
            ("企划/海雾 v1.2.zip", "海雾 v1.2"),
            ("备份.tar.gz", "备份"),
            ("海雾.7z.001", "海雾"),
            ("海雾.part2.rar", "海雾"),
            (".zip", ".zip"),
            ("没有后缀", "没有后缀"),
        ] {
            assert_eq!(archive_name(path), name);
        }
    }
}
