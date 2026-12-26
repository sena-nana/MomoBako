//! 缩略图：软件把图标放在和它颜色相近的浅底上；游戏用封面，没有封面也用图标；项目不画。

use std::path::{Path, PathBuf};

use image::imageops::{overlay, resize, FilterType};
use image::{Rgba, RgbaImage};
use serde_json::{json, Value};

use crate::folder::look::{extension, stem, Look};
use crate::folder::web::Page;
use crate::folder::{bundle, Found, Kind};
use crate::formats::pe::Pe;
use crate::{formats, open, picture};

const MAX_EDGE: u32 = 1024;
/// 图标占边长的多少。
const ICON: f32 = 0.5;
/// 比这小的图是一点一点画的，放大时不糊开。
const PIXEL_ART: u32 = 48;

/// 没有值得画的。
fn none() -> Value {
    json!({ "none": true })
}

pub fn draw(file: &Path, folder: Option<&Path>, edge: u32, output: &Path) -> Result<Value, String> {
    let edge = edge.clamp(16, MAX_EDGE);
    let image = match folder {
        Some(folder) => {
            let look = Look::new(folder);
            let found = open::found(&look, file);
            if found.kind == Kind::Project {
                return Ok(none());
            }
            let cover = cover(&look, &found).map(|cover| fitted(cover, edge));
            cover.or_else(|| folder_icon(&look, &found).map(|icon| tile(&icon, edge)))
        }
        None => {
            let name = file
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let extension = extension(&name);
            if !formats::known(&extension) {
                return Ok(none());
            }
            let facts = formats::read(file, &extension, stem(&name), true)?;
            facts.icon.map(|icon| tile(&icon, edge))
        }
    };
    let Some(image) = image else {
        return Ok(none());
    };
    let saved = image.save_with_format(output, image::ImageFormat::Png);
    saved.map_err(|error| format!("缩略图写不出来（{error}）"))?;
    Ok(json!({ "width": image.width(), "height": image.height() }))
}

fn cover(look: &Look, found: &Found) -> Option<RgbaImage> {
    if found.kind != Kind::Game {
        return None;
    }
    let name = open::cover(look, &*look.list("")?)?;
    picture::from_file(&look.path(&name))
}

/// 整个文件夹的图标：引擎规定的位置，主程序里的，再是放在外面的图标文件。
fn folder_icon(look: &Look, found: &Found) -> Option<RgbaImage> {
    if bundle::is_inside(&found.lead) {
        return bundle::icon(look);
    }
    let named = ["icon/icon.png", "www/icon/icon.png"];
    let mut places: Vec<PathBuf> = named
        .iter()
        .filter_map(|name| Some(look.path(&look.file(name)?)))
        .collect();
    // NW.js 和 Electron 的 package.json 里写着窗口图标。
    if let Some(page @ Page::Folder(folder)) = Page::find(look).as_ref() {
        let package = page.json(look, "package.json");
        let icon = package
            .as_ref()
            .and_then(|package| package.pointer("/window/icon")?.as_str());
        let icon = icon.and_then(|icon| look.file(&format!("{folder}/{icon}")));
        places.extend(icon.map(|icon| look.path(&icon)));
    }
    if let Some(icon) = places.iter().find_map(|path| picture::from_file(path)) {
        return Some(icon);
    }
    let program = (extension(&found.lead) == "exe").then(|| look.path(&found.lead));
    let own = program.and_then(|path| match Pe::open(&path) {
        Ok(pe) => pe.icon(),
        Err(error) => {
            eprintln!("icon not read {}: {error}", path.display());
            None
        }
    });
    own.or_else(|| {
        let list = look.list("")?;
        let mut names = list.files.iter().filter(|name| {
            extension(name) == "ico"
                || ["icon.png", "logo.png"].contains(&name.to_lowercase().as_str())
        });
        names.find_map(|name| picture::from_file(&look.path(name)))
    })
}

/// 缩到放得下，不裁也不放大。
fn fitted(image: RgbaImage, edge: u32) -> RgbaImage {
    let longest = image.width().max(image.height());
    if longest <= edge {
        return image;
    }
    let scale = |side: u32| (u64::from(side) * u64::from(edge) / u64::from(longest)).max(1) as u32;
    resize(
        &image,
        scale(image.width()),
        scale(image.height()),
        FilterType::Triangle,
    )
}

/// 正方形的浅底，图标居中占一半。
fn tile(icon: &RgbaImage, edge: u32) -> RgbaImage {
    let icon = trimmed(icon);
    let ground = ground(&icon);
    let mut canvas = RgbaImage::from_pixel(edge, edge, ground);
    let room = ((edge as f32 * ICON) as u32).max(1);
    let longest = icon.width().max(icon.height()).max(1);
    let scale = |side: u32| {
        (side as f32 * room as f32 / longest as f32)
            .round()
            .max(1.0) as u32
    };
    let filter = if longest <= PIXEL_ART && room >= longest {
        FilterType::Nearest
    } else {
        FilterType::CatmullRom
    };
    // 先乘上透明度再缩放，不然透明处的颜色会渗到边上。
    let mut ready = icon.clone();
    for pixel in ready.pixels_mut() {
        let alpha = u32::from(pixel[3]);
        for part in &mut pixel.0[..3] {
            *part = (u32::from(*part) * alpha / 255) as u8;
        }
    }
    let mut ready = resize(&ready, scale(icon.width()), scale(icon.height()), filter);
    for pixel in ready.pixels_mut() {
        let alpha = u32::from(pixel[3]);
        for part in &mut pixel.0[..3] {
            *part = (u32::from(*part) * 255)
                .checked_div(alpha)
                .unwrap_or(0)
                .min(255) as u8;
        }
    }
    let middle = |side: u32| i64::from((edge - side.min(edge)) / 2);
    overlay(
        &mut canvas,
        &ready,
        middle(ready.width()),
        middle(ready.height()),
    );
    canvas
}

/// 裁掉四周全透明的边：很多图标自带一圈空白，留着就显小。
fn trimmed(icon: &RgbaImage) -> RgbaImage {
    let (mut left, mut top, mut right, mut bottom) = (u32::MAX, u32::MAX, 0, 0);
    for (x, y, pixel) in icon.enumerate_pixels() {
        if pixel[3] > 8 {
            (left, top) = (left.min(x), top.min(y));
            (right, bottom) = (right.max(x + 1), bottom.max(y + 1));
        }
    }
    if left >= right || top >= bottom {
        return icon.clone();
    }
    image::imageops::crop_imm(icon, left, top, right - left, bottom - top).to_image()
}

/// 图标的主色调到很浅。越鲜艳的点说话越算数，灰的图标配灰底。
fn ground(icon: &RgbaImage) -> Rgba<u8> {
    const PLAIN: Rgba<u8> = Rgba([0xEE, 0xF0, 0xF2, 255]);
    // 色相分 12 格，取最重的一格里的平均色：直接平均会把红和绿混成土黄。
    let mut bins = [[0f64; 4]; 12];
    let mut all = 0f64;
    for pixel in icon.pixels().filter(|pixel| pixel[3] > 128) {
        let [red, green, blue] = [0, 1, 2].map(|at| f64::from(pixel[at]) / 255.0);
        let most = red.max(green).max(blue);
        let spread = most - red.min(green).min(blue);
        all += 1.0;
        if spread < 0.08 {
            continue;
        }
        let hue = if most == red {
            ((green - blue) / spread).rem_euclid(6.0)
        } else if most == green {
            (blue - red) / spread + 2.0
        } else {
            (red - green) / spread + 4.0
        };
        let bin = &mut bins[(hue * 2.0) as usize % 12];
        for (sum, part) in bin.iter_mut().zip([red, green, blue]) {
            *sum += part * spread;
        }
        bin[3] += spread;
    }
    let best = bins
        .iter()
        .max_by(|a, b| a[3].total_cmp(&b[3]))
        .copied()
        .unwrap_or_default();
    if best[3] < all * 0.03 || best[3] == 0.0 {
        return PLAIN;
    }
    // 掺进八成多的白，深浅主题里都不刺眼。
    let light = |at: usize| {
        let gray = (best[0] + best[1] + best[2]) / best[3] / 3.0;
        let part = best[at] / best[3] * 0.75 + gray * 0.25;
        ((part * 0.16 + 0.84) * 255.0).round() as u8
    };
    Rgba([light(0), light(1), light(2), 255])
}
