//! 画面以外共用的部分：系列封面和选集下面的字。

use super::aside::{self, AsideView};
use super::strip::caption;
use super::{Medium, medium};
use crate::shell::{ShellViewModel, acceptance_gap_models};

fn scene(name: &str) -> ShellViewModel {
    acceptance_gap_models()
        .into_iter()
        .find(|(scene, _)| *scene == name)
        .unwrap_or_else(|| panic!("没有场景 {name}"))
        .1
}

/// 没有另选过封面时不重复放这一帧。
#[test]
fn the_series_cover_is_only_a_chosen_one() {
    let model = scene("live-anime");
    assert_eq!(medium(&model), Some(Medium::Video));
    assert_eq!(aside::cover(&model), None);
    let view = AsideView::project(&model);
    assert_ne!(view, AsideView::default());
}

/// 名字末尾已经写了集号时不重复写；中间的数字不算。
#[test]
fn the_number_is_written_once() {
    let model = scene("live-anime");
    let (_, rows) = crate::shell::group_list::episode_list(&model);
    let words = |title: &str, number: &str| {
        let mut row = rows[0].clone();
        (row.title, row.number) = (title.into(), number.into());
        caption(&row, Medium::Video)
    };
    assert_eq!(words("潮声车站 - 03", "3"), "潮声车站 - 03");
    assert_eq!(words("潮声车站 - 00", "0"), "潮声车站 - 00");
    assert_eq!(words("某某 第2季 特别篇 5", "2"), "2 某某 第2季 特别篇 5");
    assert_eq!(words("潮位表", "4"), "4 潮位表");
}
