//! 标签和标签组能选的几种颜色。颜色跟着资源库走，不随主题变，所以写成固定的值。

/// 能选的颜色。
pub(super) const COLORS: [(&str, &str); 6] = [
    ("红", "#b3434a"),
    ("橙", "#c8553d"),
    ("黄", "#c98a12"),
    ("绿", "#5e8c61"),
    ("蓝", "#3f6fa8"),
    ("紫", "#7a5aa0"),
];

/// 颜色怎么称呼。不在列出来的几个里的（从别处带来的）说「自己的」。
pub(super) fn color_name(color: &str) -> &'static str {
    let mut colors = COLORS.iter();
    let known = colors.find(|(_, hex)| hex.eq_ignore_ascii_case(color));
    known.map_or("自己的", |(name, _)| name)
}
