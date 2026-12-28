//! 一页一页的书（PDF 和 DjVu）共用的：要画哪几页，画好的写成什么，目录怎么交回。

use std::fs;

use serde::Deserialize;
use serde_json::{json, Value};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Output {
    /// 第几页，从 0 起。
    pub index: usize,
    pub output_path: String,
}

impl Output {
    /// 画一页，成了没成都换成一条结果。画画面的库在坏页上可能中断，只算那一页没成。
    pub fn reply(&self, draw: impl FnOnce() -> Result<(), String>) -> Value {
        let drawn = std::panic::catch_unwind(std::panic::AssertUnwindSafe(draw));
        match drawn.unwrap_or_else(|_| Err("这一页画不出来".into())) {
            Ok(()) => json!({ "index": self.index, "name": "page.bmp" }),
            Err(error) => {
                eprintln!("page {} not drawn: {error}", self.index);
                json!({ "index": self.index, "error": error })
            }
        }
    }
}

/// 目录里的一条，`page` 从 0 起。
#[derive(Clone, Debug, PartialEq)]
pub struct Contents {
    pub title: String,
    pub level: u8,
    pub page: usize,
}

impl Contents {
    pub fn value(&self) -> Value {
        json!({ "title": self.title, "level": self.level, "page": self.page })
    }
}

/// 写成不压缩的 BMP：宿主马上就读，读完就删，压缩白费时间。
pub fn write_picture(path: &str, (width, height): (u32, u32), rgba: &[u8]) -> Result<(), String> {
    let row = width as usize * 3;
    let padded = row.next_multiple_of(4);
    let size = padded * height as usize;
    if width == 0 || height == 0 || rgba.len() != width as usize * height as usize * 4 {
        return Err("画出来的画面不完整".into());
    }
    let mut file = Vec::with_capacity(54 + size);
    file.extend_from_slice(b"BM");
    file.extend_from_slice(&(54 + size as u32).to_le_bytes());
    file.extend_from_slice(&[0; 4]);
    file.extend_from_slice(&54_u32.to_le_bytes());
    file.extend_from_slice(&40_u32.to_le_bytes());
    file.extend_from_slice(&width.to_le_bytes());
    file.extend_from_slice(&height.to_le_bytes());
    file.extend_from_slice(&[1, 0, 24, 0]);
    file.resize(54, 0);
    // 从最底下一行往上存，颜色是蓝绿红的次序。
    for line in rgba.chunks_exact(width as usize * 4).rev() {
        for pixel in line.chunks_exact(4) {
            file.extend_from_slice(&[pixel[2], pixel[1], pixel[0]]);
        }
        file.resize(file.len() + padded - row, 0);
    }
    fs::write(path, file).map_err(|error| format!("写不出来（{error}）"))
}
