//! 门槛的依据：现画五类图，各做十二种改动，量漏报（改过的认不出原图）和误报（不相干的两张认成一样）。
//!
//! 平时跑小的一批，挡住改坏的。大的一批用发布模式跑一次
//! （`cargo test --release … measure_a_large_batch -- --ignored --nocapture`），结果：
//!
//! 不相干的 4,498,500 对里认错的：「很像」3 对，都是白底上一个简单形状的图标；「有点像」29 对，图标 21、同一构图的人像 8。
//! 照片、插画和整页文字没有认错的。认不出原图的（每种改动 600 张）：
//!
//! | 改动 | 很像 | 有点像 |
//! | --- | --- | --- |
//! | 缩到三成 | 0.7% | 0.7% |
//! | 存成质量 30 的 JPEG | 0% | 0% |
//! | 调亮两成 / 调暗四分之一 | 0.5% / 0% | 0.2% / 0% |
//! | 对比度加三成 | 8.0% | 7.7% |
//! | 缩小、调亮又压缩 | 1.5% | 0.8% |
//! | 四边各裁 1% / 3% / 5% | 0.3% / 24.3% / 2.5% | 0.3% / 4.7% / 2.5% |
//! | 加水印 / 加一行大字 | 3.5% / 20.7% | 0.5% / 3.5% |
//! | 一侧裁掉一成 | 99.2% | 94.0% |
//!
//! 一侧裁掉很多的认不出来。色彩放宽到 32，「有点像」认错的变成 81 对，只多认出一半调过对比度的，不值得。

use super::pictures::{thumbnail, Edit, Subject};
use super::*;

/// 两档一起量。
const LEVELS: [Closeness; 2] = [Closeness::Very, Closeness::Somewhat];

struct Measured {
    pairs: usize,
    /// 不相干却认成像的，按两张各是哪一类。
    mistaken: [Vec<(Subject, Subject)>; 2],
    /// 每种改动认不出原图的百分比。
    missed: Vec<(Edit, [f64; 2])>,
}

/// 每类画 `each` 张两两比，其中前 `edited` 张再做各种改动。
fn measure(each: u64, edited: u64) -> Measured {
    let mut pictures = Vec::new();
    let mut originals = Vec::new();
    for subject in Subject::ALL {
        for seed in 0..each {
            let image = subject.draw(seed);
            let print = Fingerprint::of(&thumbnail(&image)).expect("画出来的图都有起伏");
            if seed < edited {
                originals.push((print.clone(), image));
            }
            pictures.push((subject, print));
        }
    }
    let mut measured = Measured {
        pairs: 0,
        mistaken: [Vec::new(), Vec::new()],
        missed: Vec::new(),
    };
    for (index, (subject, print)) in pictures.iter().enumerate() {
        for (other, against) in &pictures[..index] {
            measured.pairs += 1;
            for (level, closeness) in LEVELS.into_iter().enumerate() {
                if print.is_like(against, closeness) {
                    measured.mistaken[level].push((*subject, *other));
                }
            }
        }
    }
    for edit in Edit::ALL {
        let mut missed = [0; 2];
        for (print, image) in &originals {
            let changed = Fingerprint::of(&thumbnail(&edit.apply(image)));
            for (level, closeness) in LEVELS.into_iter().enumerate() {
                let known = changed
                    .as_ref()
                    .is_some_and(|changed| changed.is_like(print, closeness));
                missed[level] += usize::from(!known);
            }
        }
        let percent = missed.map(|count| 100.0 * count as f64 / originals.len() as f64);
        measured.missed.push((edit, percent));
    }
    measured
}

/// 缩放、换格式、调明暗在「很像」里就要认出来；裁一圈边、加字的在「有点像」里认出来；不相干的不能混进来。
#[test]
fn edited_pictures_are_found_and_unrelated_ones_are_not() {
    let measured = measure(8, 3);
    assert_eq!(
        measured.mistaken[0],
        [],
        "「很像」里有不相干的，共 {} 对",
        measured.pairs
    );
    assert!(
        measured.mistaken[1].len() <= 1,
        "「有点像」里不相干的太多：{:?}",
        measured.mistaken[1]
    );
    for (edit, [very, somewhat]) in measured.missed {
        let (very_most, somewhat_most) = match edit {
            Edit::Trimmed(1) => (7.0, 7.0),
            Edit::Trimmed(5) => (14.0, 7.0),
            Edit::Trimmed(_) | Edit::Watermark | Edit::Caption => (60.0, 14.0),
            // 一侧裁掉一成的认不出来，合同里也没有说能认。
            Edit::CutSide => (100.0, 100.0),
            Edit::MoreContrast => (14.0, 14.0),
            // 每种只有 15 张，漏一张就是 7%。
            _ => (7.0, 7.0),
        };
        assert!(very <= very_most, "很像：{edit:?} 漏了 {very:.0}%");
        assert!(
            somewhat <= somewhat_most,
            "有点像：{edit:?} 漏了 {somewhat:.0}%"
        );
    }
}

#[test]
#[ignore = "量门槛用，要几分钟"]
fn measure_a_large_batch() {
    let measured = measure(600, 120);
    println!("不相干的 {} 对", measured.pairs);
    for (closeness, mistaken) in LEVELS.into_iter().zip(&measured.mistaken) {
        let of = |subject| mistaken.iter().filter(|pair| pair.0 == subject).count();
        let by = Subject::ALL.map(|subject| (subject, of(subject)));
        println!("{closeness:?} 认错 {} 对 {by:?}", mistaken.len());
    }
    for (edit, [very, somewhat]) in measured.missed {
        println!("{edit:?} 漏 {very:.1}% / {somewhat:.1}%");
    }
}
