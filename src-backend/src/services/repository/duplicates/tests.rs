//! 指纹和分组的测试。图都是现画的，见 `pictures.rs`。

mod accuracy;
mod pictures;

use std::time::Instant;

use image::{DynamicImage, Rgb, RgbImage};

use super::fingerprint::Fingerprint;
use super::near::group_similar;
use super::Closeness;
use pictures::{blend, thumbnail, Dice, Edit, Subject};

fn print_of(image: &RgbImage) -> Fingerprint {
    Fingerprint::of(&thumbnail(image)).expect("有起伏的图")
}

fn groups(pictures: &[Fingerprint], closeness: Closeness) -> Vec<Vec<usize>> {
    group_similar(pictures, closeness, |_| false, || false).expect("没有叫停")
}

#[test]
fn stored_bytes_read_back_the_same() {
    let print = print_of(&Subject::Photo.draw(1));
    let bytes = print.to_bytes();
    assert_eq!(Fingerprint::from_bytes(&bytes), Some(print));
    assert_eq!(Fingerprint::from_bytes(&bytes[1..]), None);
    assert_eq!(Fingerprint::from_bytes(&[]), None);
}

/// 纯色和空白页互相都像，不参加比较。
#[test]
fn a_picture_without_content_has_no_fingerprint() {
    let blank = |color| DynamicImage::ImageRgb8(RgbImage::from_pixel(200, 300, Rgb(color)));
    assert_eq!(Fingerprint::of(&blank([255; 3])), None);
    assert_eq!(Fingerprint::of(&blank([20, 90, 200])), None);
    assert_eq!(Fingerprint::of(&DynamicImage::new_rgb8(0, 0)), None);
}

/// 构图一样、只有颜色不同的不是一张。
#[test]
fn the_same_drawing_in_other_colours_is_not_the_same_picture() {
    let red = Subject::Portrait.draw(3);
    let mut blue = red.clone();
    for pixel in blue.pixels_mut() {
        pixel.0.rotate_left(1);
    }
    assert!(!print_of(&red).is_like(&print_of(&blue), Closeness::Somewhat));
}

/// 中间那张和两头都像、两头互相不像：不能靠它把两头串进一组。
#[test]
fn likeness_is_never_passed_on() {
    let (one, two) = (Subject::Photo.draw(1), Subject::Photo.draw(2));
    let (mut left, mut right) = (0, 100);
    let print = |share| print_of(&blend(&one, &two, share));
    let middle = print(50);
    while !print(left).is_like(&middle, Closeness::Somewhat) {
        left += 1;
    }
    while !print(right).is_like(&middle, Closeness::Somewhat) {
        right -= 1;
    }
    let (left, right) = (print(left), print(right));
    assert!(!left.is_like(&right, Closeness::Somewhat));
    let ends_first = [left.clone(), middle.clone(), right.clone()];
    assert_eq!(groups(&ends_first, Closeness::Somewhat), [vec![0, 1]]);
    let middle_first = [middle, left, right];
    assert_eq!(groups(&middle_first, Closeness::Somewhat), [vec![0, 1, 2]]);
}

/// 说过「不是一回事」的一组不再出现，里面的仍然能和后来的另一张成组。
#[test]
fn a_settled_group_gives_its_members_back() {
    let one = Subject::Shapes.draw(5);
    let again = Edit::Smaller.apply(&one);
    let pictures = [
        print_of(&one),
        print_of(&again),
        print_of(&Edit::RoughJpeg.apply(&one)),
    ];
    let settled = |group: &[usize]| group == [0, 1, 2];
    let found = group_similar(&pictures, Closeness::Very, settled, || false).expect("没有叫停");
    assert_eq!(found, [vec![1, 2]]);
}

#[test]
fn grouping_stops_when_told() {
    let pictures = [
        print_of(&Subject::Icon.draw(1)),
        print_of(&Subject::Icon.draw(1)),
    ];
    assert_eq!(groups(&pictures, Closeness::Very), [vec![0, 1]]);
    assert_eq!(
        group_similar(&pictures, Closeness::Very, |_| false, || true),
        None
    );
}

/// 随便的一个指纹，和现画的图一样分布在各处；`near` 是只差几位的。
fn made_up(dice: &mut Dice, length: usize, near: Option<&[u8]>) -> Vec<u8> {
    match near {
        Some(bytes) => {
            let mut bytes = bytes.to_vec();
            bytes[dice.range(0, 8) as usize] ^= 1 << dice.range(0, 8);
            bytes
        }
        None => (0..length).map(|_| dice.range(0, 256) as u8).collect(),
    }
}

/// `count` 张里每十张有一对，另有 `crowd` 张都差不多。
pub(super) fn library(count: usize, crowd: usize) -> Vec<Fingerprint> {
    let mut dice = Dice::new(9);
    let length = print_of(&Subject::Icon.draw(1)).to_bytes().len();
    let mut bytes: Vec<Vec<u8>> = Vec::with_capacity(count);
    for index in 0..count {
        let near = match index {
            _ if index > 0 && index < crowd => Some(0),
            _ if index >= crowd && index % 10 == 9 => Some(index - 5),
            _ => None,
        };
        let made = made_up(&mut dice, length, near.map(|near| bytes[near].as_slice()));
        bytes.push(made);
    }
    bytes
        .iter()
        .map(|bytes| Fingerprint::from_bytes(bytes).expect("长度一样"))
        .collect()
}

#[test]
fn pairs_and_crowds_are_all_found_across_batches() {
    let found = groups(&library(2_000, 700), Closeness::Very);
    assert_eq!(found[0].len(), 700);
    assert_eq!(found.len(), 1 + 130);
    assert!(found[1..].iter().all(|group| group.len() == 2));
}

/// 十万张在几秒内分完，几万张都差不多时也一样。用发布模式跑：
/// `cargo test --release … a_hundred_thousand -- --ignored --nocapture`。
#[test]
#[ignore = "量速度用，调试模式太慢"]
fn a_hundred_thousand_pictures_take_seconds() {
    for crowd in [0, 40_000] {
        let library = library(100_000, crowd);
        let start = Instant::now();
        let found = groups(&library, Closeness::Somewhat);
        println!(
            "{crowd} 张差不多的：{} 组，{:?}",
            found.len(),
            start.elapsed()
        );
        assert!(start.elapsed().as_secs() < 20);
    }
}
