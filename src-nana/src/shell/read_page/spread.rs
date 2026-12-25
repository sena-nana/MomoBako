//! 一本书怎么摊开：双页时哪两页并在一起，一开多大，连着往下读时每一页多高。只有算术，不认得界面。

/// 一页的宽高；取页插件没量出来时没有，取到画面以后补上。
pub(super) type Size = Option<(u32, u32)>;
/// 不知道宽高的页先当成这个比例的竖页。
const SHEET: f32 = 2.0 / 3.0;

/// 宽比高。很长的条漫和坏数据夹在范围里，算出来的高度不会没边。
pub(super) fn aspect(size: Size) -> f32 {
    match size {
        Some((width, height)) if width > 0 && height > 0 => {
            (width as f32 / height as f32).clamp(0.02, 20.0)
        }
        _ => SHEET,
    }
}

/// 一开：前一页，和并在一起的后一页。
pub(super) type Spread = (usize, Option<usize>);

/// 整本书分成一开一开。`paired` 为假时一页一开。
///
/// 从头往后走：第一页可以单独放（封面后面的页才照印刷时那样左右对上）；横着的页本来就是一整开，单独占；
/// 其余的和紧跟着的一页并在一起，后面那页是横的时候自己单独占一开。
pub(super) fn spreads(pages: &[Size], paired: bool, cover_alone: bool) -> Vec<Spread> {
    let wide = |index: usize| aspect(pages[index]) > 1.0;
    let mut all = Vec::new();
    let mut index = 0;
    while index < pages.len() {
        let alone = !paired
            || index == 0 && cover_alone
            || wide(index)
            || index + 1 >= pages.len()
            || wide(index + 1);
        let second = (!alone).then_some(index + 1);
        all.push((index, second));
        index += if alone { 1 } else { 2 };
    }
    all
}

/// 哪一开里有这一页。
pub(super) fn spread_at(all: &[Spread], page: usize) -> usize {
    all.partition_point(|(first, _)| *first <= page)
        .saturating_sub(1)
}

/// 一开里的几页放进 `room` 有多大：一样高，合起来不超出。
pub(super) fn fit(aspects: &[f32], room: (f32, f32)) -> Vec<(f32, f32)> {
    let total = aspects.iter().sum::<f32>().max(0.02);
    let height = room.1.min(room.0 / total).max(1.0);
    aspects.iter().map(|one| (one * height, height)).collect()
}

/// 一列里的位置：第几行，和这一行里走了多少（0 到 1）。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Spot {
    pub row: usize,
    pub within: f32,
}

/// 离顶上 `y` 的地方落在哪一行。
pub(super) fn spot_at(heights: &[f32], y: f32) -> Spot {
    let mut top = 0.0;
    for (row, height) in heights.iter().enumerate() {
        if y < top + height || row + 1 == heights.len() {
            let within = if *height > 0.0 {
                ((y - top) / height).clamp(0.0, 1.0)
            } else {
                0.0
            };
            return Spot { row, within };
        }
        top += height;
    }
    Spot::default()
}

/// 这个位置离顶上多远。
pub(super) fn offset_of(heights: &[f32], spot: Spot) -> f32 {
    let above = heights.iter().take(spot.row).sum::<f32>();
    above + heights.get(spot.row).unwrap_or(&0.0) * spot.within
}

#[cfg(test)]
mod tests {
    use super::*;

    const TALL: Size = Some((800, 1200));
    const WIDE: Size = Some((1600, 1200));

    /// 封面单独放，后面两页一开；横页自己一开，它前面落单的那页也自己一开。
    #[test]
    fn pages_pair_up_around_wide_ones() {
        let pages = [TALL, TALL, None, TALL, WIDE, TALL, TALL];
        assert_eq!(
            spreads(&pages, true, true),
            [(0, None), (1, Some(2)), (3, None), (4, None), (5, Some(6))]
        );
        assert_eq!(spreads(&pages, true, false)[0], (0, Some(1)));
        assert_eq!(spreads(&pages, false, true).len(), 7);
        assert!(spreads(&[], true, true).is_empty());
    }

    #[test]
    fn a_page_is_found_in_its_spread() {
        let all = spreads(&[TALL; 6], true, true);
        assert_eq!(spread_at(&all, 0), 0);
        assert_eq!(spread_at(&all, 2), 1);
        assert_eq!(spread_at(&all, 5), 3);
    }

    /// 两页一样高，合起来贴着窄的那一边。
    #[test]
    fn a_spread_fits_the_room() {
        assert_eq!(fit(&[0.7, 0.7], (832.0, 576.0))[0], (0.7 * 576.0, 576.0));
        let narrow = fit(&[1.0, 1.0], (400.0, 576.0));
        assert_eq!(narrow, [(200.0, 200.0), (200.0, 200.0)]);
    }

    /// 位置和离顶上多远互相换得回来，高度变了以后还停在同一页的同一处。
    #[test]
    fn a_spot_survives_a_resize() {
        let heights = [100.0, 200.0, 50.0];
        let spot = spot_at(&heights, 150.0);
        assert_eq!((spot.row, spot.within), (1, 0.25));
        assert_eq!(offset_of(&heights, spot), 150.0);
        assert_eq!(offset_of(&[200.0, 400.0, 100.0], spot), 300.0);
        assert_eq!(spot_at(&heights, 999.0).row, 2);
        assert_eq!(spot_at(&[], 10.0), Spot::default());
    }
}
