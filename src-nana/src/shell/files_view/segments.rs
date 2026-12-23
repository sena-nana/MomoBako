//! 段落布局的分段：按收集时间把卡片切成「今天」「上周」「11 月」这样的段。

use std::sync::Arc;

use super::super::files::local_time;
use super::cards::CardFace;

/// 一段：标题和这一段的卡片。
#[derive(Clone, Debug)]
pub(super) struct Segment {
    pub title: String,
    pub faces: Vec<Arc<CardFace>>,
}

/// 按收集的那一天分段，新的在前，没有时间的放最后。
///
/// 能排序的目录由后端按收集时间倒序分页，这里再稳定排一次，给不能换排序的列表（分类、智能文件夹）用。
pub(super) fn segments(faces: &[Arc<CardFace>], today: i64) -> Vec<Segment> {
    let mut ordered = faces.to_vec();
    ordered.sort_by_key(|face| std::cmp::Reverse(face.collected));
    let mut segments: Vec<Segment> = Vec::new();
    for face in ordered {
        let title = title(face.collected, today);
        match segments.last_mut() {
            Some(segment) if segment.title == title => segment.faces.push(face),
            _ => segments.push(Segment {
                title,
                faces: vec![face],
            }),
        }
    }
    segments
}

/// 这一天属于哪一段：今天、昨天、本周、上周、本月，再往前按月，跨年带上年份。周一是一周的第一天。
fn title(day: Option<i64>, today: i64) -> String {
    let Some(day) = day else {
        return "时间未知".into();
    };
    // 1970-01-01 是星期四。
    let week = |day: i64| (day + 3).div_euclid(7);
    match (today - day, week(today) - week(day)) {
        (..=0, _) => return "今天".into(),
        (1, _) => return "昨天".into(),
        (_, 0) => return "本周".into(),
        (_, 1) => return "上周".into(),
        _ => {}
    }
    let (year, month) = local_time::year_month(day);
    match local_time::year_month(today) {
        now if now == (year, month) => "本月".into(),
        (this_year, _) if this_year == year => format!("{month} 月"),
        _ => format!("{year} 年 {month} 月"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_fall_into_readable_segments() {
        // 2026-12-23，星期三。
        let today = local_time::local_day("2026-12-23T08:00:00Z").unwrap();
        let at = |date: &str| title(local_time::local_day(&format!("{date}T08:00:00Z")), today);
        assert_eq!(at("2026-12-24"), "今天", "时钟有偏差时不出现未来的段");
        assert_eq!(at("2026-12-23"), "今天");
        assert_eq!(at("2026-12-22"), "昨天");
        assert_eq!(at("2026-12-21"), "本周");
        assert_eq!(at("2026-12-20"), "上周");
        assert_eq!(at("2026-12-14"), "上周");
        assert_eq!(at("2026-12-13"), "本月");
        assert_eq!(at("2026-11-30"), "11 月");
        assert_eq!(at("2025-12-23"), "2025 年 12 月");
        assert_eq!(title(None, today), "时间未知");
    }
}
