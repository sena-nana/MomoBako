//! 一条结果有多像要找的：比名字，再比年份。

use momobako_mutsuki_plugin_sdk::similarity::similarity;

use crate::{answer::Title, Wanted};

/// 低于这个匹配度的不给用户看。
pub(crate) const MIN_CONFIDENCE: f64 = 0.5;
/// 名字差得这么远时，年份再对也不是同一部。
const MIN_NAME: f64 = 0.5;
const NAME_WEIGHT: f64 = 0.7;
const YEAR_WEIGHT: f64 = 0.3;
/// 不知道年份时分不清同名的几部，最多给到这里。
const WITHOUT_YEAR: f64 = 0.9;

/// 名字和年份加权平均。`first` 是服务排在最前的一条。不像的是空的。
pub(crate) fn confidence(title: &Title, first: bool, wanted: &Wanted) -> Option<f64> {
    let theirs = [Some(title.name.as_str()), title.original_name.as_deref()];
    let ours = [&wanted.query.title, &wanted.query.original_title];
    let name = theirs
        .iter()
        .flatten()
        .flat_map(|theirs| ours.map(|ours| similarity(ours, theirs)))
        .fold(0.0, f64::max);
    let year = wanted
        .year()
        .map(|year| same_year(year, title.year(), wanted.season()));
    // TMDB 也按别名搜，别名不在应答里：排在最前、年份又对得上的，名字不像也留着，只是匹配度低。
    let name = if first && year == Some(1.0) {
        name.max(MIN_NAME)
    } else {
        name
    };
    if name < MIN_NAME {
        return None;
    }
    Some(match year {
        Some(year) => NAME_WEIGHT * name + YEAR_WEIGHT * year,
        None => WITHOUT_YEAR * name,
    })
}

/// 年份有多对得上，0 到 1。差一年常是各地上映早晚不同。剧的年份是第一季的，文件名里写的常是这一季的，
/// 所以后面几季晚几年也算像。
fn same_year(ours: i64, theirs: Option<i64>, season: Option<i64>) -> f64 {
    let Some(theirs) = theirs else {
        return 0.0;
    };
    match ours - theirs {
        0 => 1.0,
        -1 | 1 => 0.7,
        later if later > 0 && season.is_some_and(|season| season != 1) => 0.8,
        _ => 0.0,
    }
}
