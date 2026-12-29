//! 现画的图：同一个种子每次画出来都一样，不带真图进仓库。

use image::{imageops, DynamicImage, Rgb, RgbImage};

/// 小的伪随机数（xorshift），测试要每次都一样。
pub(super) struct Dice(u64);

impl Dice {
    pub(super) fn new(seed: u64) -> Self {
        let mut dice = Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        for _ in 0..4 {
            dice.next();
        }
        dice
    }

    pub(super) fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// `from` 到 `to`，不含 `to`。
    pub(super) fn range(&mut self, from: i32, to: i32) -> i32 {
        from + (self.next() >> 33) as i32 % (to - from)
    }

    fn unit(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1_u64 << 24) as f32
    }

    fn color(&mut self) -> Rgb<u8> {
        Rgb([0; 3].map(|_: i32| self.range(0, 256) as u8))
    }
}

/// 画哪一类。后三类是最容易认错的：版式一样，只有细处不同。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Subject {
    Photo,
    Shapes,
    Page,
    Portrait,
    Icon,
}

impl Subject {
    pub(super) const ALL: [Self; 5] = [
        Self::Photo,
        Self::Shapes,
        Self::Page,
        Self::Portrait,
        Self::Icon,
    ];

    pub(super) fn draw(self, seed: u64) -> RgbImage {
        let mut dice = Dice::new(seed * 8 + self as u64 + 1);
        match self {
            Self::Photo => photo(&mut dice),
            Self::Shapes => shapes(&mut dice),
            Self::Page => page(&mut dice),
            Self::Portrait => portrait(&mut dice),
            Self::Icon => icon(&mut dice),
        }
    }
}

fn canvas(dice: &mut Dice) -> (i32, i32) {
    [(400, 300), (300, 400), (360, 360)][dice.range(0, 3) as usize]
}

/// 几层粗细不同的起伏叠在一起，明暗和颜色的分布像照片。
fn photo(dice: &mut Dice) -> RgbImage {
    let (width, height) = canvas(dice);
    let mut sum = vec![[0.0_f32; 3]; (width * height) as usize];
    for octave in 1..7 {
        let cells = 1 << octave;
        let weight = 60.0 / 1.7_f32.powi(octave);
        let mut grid = Vec::new();
        for _ in 0..(cells + 1) * (cells + 1) {
            let light = dice.unit() * 2.0 - 1.0;
            grid.push([0; 3].map(|_: i32| light + (dice.unit() - 0.5) * 0.8));
        }
        for (index, value) in sum.iter_mut().enumerate() {
            let (x, y) = (index as i32 % width, index as i32 / width);
            let place = |at: i32, size: i32| {
                let at = at as f32 / size as f32 * cells as f32;
                let part = at.fract();
                (at as i32, part * part * (3.0 - 2.0 * part))
            };
            let ((left, across), (top, down)) = (place(x, width), place(y, height));
            let at = |x: i32, y: i32| grid[(y * (cells + 1) + x) as usize];
            for (channel, value) in value.iter_mut().enumerate() {
                let line = |y: i32| {
                    at(left, y)[channel] * (1.0 - across) + at(left + 1, y)[channel] * across
                };
                *value += weight * (line(top) * (1.0 - down) + line(top + 1) * down) * 2.0;
            }
        }
    }
    let base = 90.0 + dice.unit() * 70.0;
    RgbImage::from_fn(width as u32, height as u32, |x, y| {
        Rgb(sum[(y as i32 * width + x as i32) as usize].map(|value| (value + base) as u8))
    })
}

fn rectangle(image: &mut RgbImage, [left, top, right, bottom]: [i32; 4], color: Rgb<u8>) {
    let (width, height) = (image.width() as i32, image.height() as i32);
    for y in top.max(0)..bottom.min(height) {
        for x in left.max(0)..right.min(width) {
            image.put_pixel(x as u32, y as u32, color);
        }
    }
}

fn ellipse(image: &mut RgbImage, [x, y, across, down]: [i32; 4], color: Rgb<u8>) {
    let (width, height) = (image.width() as i32, image.height() as i32);
    for at_y in (y - down).max(0)..(y + down).min(height) {
        for at_x in (x - across).max(0)..(x + across).min(width) {
            let part = |distance: i32, radius: i32| (distance as f32 / radius as f32).powi(2);
            if part(at_x - x, across) + part(at_y - y, down) <= 1.0 {
                image.put_pixel(at_x as u32, at_y as u32, color);
            }
        }
    }
}

fn blob(image: &mut RgbImage, dice: &mut Dice, [x, y, across, down]: [i32; 4], color: Rgb<u8>) {
    if dice.range(0, 2) == 0 {
        rectangle(image, [x - across, y - down, x + across, y + down], color);
    } else {
        ellipse(image, [x, y, across, down], color);
    }
}

fn shapes(dice: &mut Dice) -> RgbImage {
    let (width, height) = canvas(dice);
    let mut image = RgbImage::from_pixel(width as u32, height as u32, dice.color());
    for _ in 0..dice.range(3, 9) {
        let place = [
            dice.range(0, width),
            dice.range(0, height),
            dice.range(12, 95),
            dice.range(12, 95),
        ];
        let color = dice.color();
        blob(&mut image, dice, place, color);
    }
    image
}

/// 白纸黑字的一页：每页版式一样，只有字不同。
fn page(dice: &mut Dice) -> RgbImage {
    let mut image = RgbImage::from_pixel(300, 400, Rgb([255; 3]));
    let mut top = 25;
    while top < 375 {
        if dice.range(0, 8) == 0 {
            top += 18;
        }
        let end = if dice.range(0, 10) < 3 {
            dice.range(100, 275)
        } else {
            275
        };
        let mut left = 25;
        while left < end {
            let word = dice.range(6, 34);
            for letter in 0..word / 5 {
                let at = left + letter * 5;
                let tall = dice.range(5, 9);
                rectangle(
                    &mut image,
                    [at, top + 9 - tall, at + 3, top + 9],
                    Rgb([25; 3]),
                );
            }
            left += word + 5;
        }
        top += 15;
    }
    image
}

/// 纯色底中间一个人像，构图都一样。
fn portrait(dice: &mut Dice) -> RgbImage {
    let mut image = RgbImage::from_pixel(300, 360, dice.color());
    let radius = dice.range(54, 78);
    let (x, y) = (150 + dice.range(-18, 18), 150 + dice.range(-18, 18));
    let (body, hair, face) = (dice.color(), dice.color(), dice.color());
    ellipse(&mut image, [x, y + radius + 140, 120, 146], body);
    ellipse(&mut image, [x, y - 6, radius + 5, radius + 5], hair);
    let down = dice.range(8, 26);
    ellipse(&mut image, [x, y + down, radius - 8, radius - 12], face);
    image
}

/// 白底中间一两个简单形状。
fn icon(dice: &mut Dice) -> RgbImage {
    let mut image = RgbImage::from_pixel(320, 320, Rgb([255; 3]));
    for _ in 0..dice.range(1, 4) {
        let place = [
            dice.range(75, 245),
            dice.range(75, 245),
            dice.range(19, 94),
            dice.range(19, 94),
        ];
        let color = dice.color();
        blob(&mut image, dice, place, color);
    }
    image
}

/// 对一张图做过的改动。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Edit {
    Smaller,
    RoughJpeg,
    Brighter,
    Darker,
    MoreContrast,
    SmallerRoughBrighter,
    Trimmed(u32),
    CutSide,
    Watermark,
    Caption,
}

impl Edit {
    pub(super) const ALL: [Self; 12] = [
        Self::Smaller,
        Self::RoughJpeg,
        Self::Brighter,
        Self::Darker,
        Self::MoreContrast,
        Self::SmallerRoughBrighter,
        Self::Trimmed(1),
        Self::Trimmed(3),
        Self::Trimmed(5),
        Self::CutSide,
        Self::Watermark,
        Self::Caption,
    ];

    pub(super) fn apply(self, image: &RgbImage) -> RgbImage {
        let (width, height) = image.dimensions();
        let each = |change: &dyn Fn(f32) -> f32| {
            let mut image = image.clone();
            for pixel in image.pixels_mut() {
                pixel.0 = pixel.0.map(|value| change(f32::from(value)) as u8);
            }
            image
        };
        match self {
            Self::Smaller => imageops::resize(
                image,
                width * 3 / 10,
                height * 3 / 10,
                imageops::FilterType::Lanczos3,
            ),
            Self::RoughJpeg => jpeg(image, 30),
            Self::Brighter => each(&|value| value * 1.2),
            Self::Darker => each(&|value| value * 0.75),
            Self::MoreContrast => each(&|value| (value - 128.0) * 1.3 + 128.0),
            Self::SmallerRoughBrighter => {
                jpeg(&Self::Smaller.apply(&Self::Brighter.apply(image)), 50)
            }
            Self::Trimmed(percent) => {
                let (left, top) = (width * percent / 100, height * percent / 100);
                imageops::crop_imm(image, left, top, width - 2 * left, height - 2 * top).to_image()
            }
            Self::CutSide => imageops::crop_imm(image, 0, 0, width * 9 / 10, height).to_image(),
            Self::Watermark => written(image, 28),
            Self::Caption => written(image, 11),
        }
    }
}

/// 在下方写一行白字黑边的「字」，字高是图高的几分之一。
fn written(image: &RgbImage, part: u32) -> RgbImage {
    let mut image = image.clone();
    let (width, height) = (image.width() as i32, image.height() as i32);
    let tall = height / part as i32;
    let top = height * 8 / 10;
    let stroke = (tall / 5).max(1);
    for letter in 0..12 {
        let left = width / 10 + letter * tall * 7 / 10;
        let bar = top + letter % 3 * tall / 3;
        let strokes = [
            [left, top, left + stroke, top + tall],
            [left, bar, left + tall / 2, bar + stroke],
        ];
        for [a, b, c, d] in strokes {
            rectangle(&mut image, [a - 1, b - 1, c + 1, d + 1], Rgb([0; 3]));
        }
        for stroke in strokes {
            rectangle(&mut image, stroke, Rgb([255; 3]));
        }
    }
    image
}

pub(super) fn jpeg(image: &RgbImage, quality: u8) -> RgbImage {
    let mut bytes = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, quality)
        .encode_image(image)
        .expect("存成 JPEG");
    image::load_from_memory(&bytes)
        .expect("读回 JPEG")
        .into_rgb8()
}

/// 照缩略图的做法存一遍再读回来。
pub(super) fn thumbnail(image: &RgbImage) -> DynamicImage {
    DynamicImage::ImageRgb8(jpeg(image, 75))
}

/// 两张图混在一起，`share` 是第二张占的百分之几。
pub(super) fn blend(one: &RgbImage, two: &RgbImage, share: u32) -> RgbImage {
    let two = imageops::resize(
        two,
        one.width(),
        one.height(),
        imageops::FilterType::Triangle,
    );
    let mut mixed = one.clone();
    for (pixel, other) in mixed.pixels_mut().zip(two.pixels()) {
        for (value, other) in pixel.0.iter_mut().zip(other.0) {
            *value = ((u32::from(*value) * (100 - share) + u32::from(other) * share) / 100) as u8;
        }
    }
    mixed
}
