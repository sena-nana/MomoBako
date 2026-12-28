//! STL，文字和二进制两种。只有三角形，没有单位和材质；按打印和 CAD 的习惯当 Z 朝上。

use std::io::Read;
use std::path::Path;

use crate::files::{self, MAX_BYTES};
use crate::math::V3;
use crate::model::{is_position, Facts, Material, Model, Up, MAX_TRIANGLES, TOO_BIG};
use momobako_mutsuki_plugin_sdk::disk;

const HEAD: usize = 84;
const RECORD: usize = 50;

/// 二进制的有几个三角形；是文字的没有。
///
/// 二进制的前 80 字节可以随便写，不少也以 `solid` 开头，所以先对大小：对得上就是二进制；对不上时看
/// 开头像不像文字的写法。
fn binary_count(head: &[u8], size: u64) -> Result<Option<usize>, String> {
    let is_text = || {
        let start = String::from_utf8_lossy(head)
            .trim_start()
            .to_ascii_lowercase();
        start.starts_with("solid") && !head.contains(&0)
    };
    let Some(count) = head.get(80..HEAD) else {
        return if is_text() {
            Ok(None)
        } else {
            Err("文件不完整".into())
        };
    };
    let count = u32::from_le_bytes([count[0], count[1], count[2], count[3]]) as usize;
    let written = HEAD as u64 + count as u64 * RECORD as u64;
    if written != size && is_text() {
        return Ok(None);
    }
    let there = ((size - HEAD as u64) / RECORD as u64) as usize;
    if there < count {
        eprintln!("stl is cut short: {there} of {count} triangles are there");
    }
    Ok(Some(count.min(there)))
}

fn facts(triangles: usize) -> Facts {
    Facts {
        triangles: triangles as u64,
        // 每个三角形各写各的三个点。
        vertices: triangles as u64 * 3,
        up: Up::Z,
        ..Facts::default()
    }
}

/// 只数数。二进制的读个头就够了。
pub fn count(path: &Path) -> Result<Facts, String> {
    let failed = |error: std::io::Error| format!("读不出文件（{error}）");
    let file = disk::open(path).map_err(failed)?;
    let size = file.metadata().map_err(failed)?.len();
    let mut head = Vec::new();
    file.take(HEAD as u64)
        .read_to_end(&mut head)
        .map_err(failed)?;
    if let Some(count) = binary_count(&head, size)? {
        return Ok(facts(count));
    }
    let mut triangles = 0;
    each_text(&files::read(path, MAX_BYTES)?, |_| {
        triangles += 1;
        Ok(())
    })?;
    Ok(facts(triangles))
}

pub fn read(path: &Path) -> Result<Model, String> {
    let bytes = files::read(path, MAX_BYTES)?;
    let mut model = Model::new(Facts::default());
    model.sides_unknown = true;
    model.materials.push(Material {
        color: Material::PLAIN,
        double_sided: true,
        ..Material::default()
    });
    let mut total = 0;
    let mut corners = Vec::new();
    // 文件里写的法线不用：常常是零或反的，由顶点的次序算。
    let mut put = |triangle: [V3; 3]| {
        total += 1;
        if total > MAX_TRIANGLES {
            return Err(TOO_BIG.to_string());
        }
        if triangle.iter().all(|position| is_position(*position)) {
            corners.extend(triangle);
        }
        Ok(())
    };
    match binary_count(&bytes[..bytes.len().min(HEAD)], bytes.len() as u64)? {
        Some(count) => {
            for record in bytes[HEAD..].chunks_exact(RECORD).take(count) {
                let number = |at: usize| {
                    let at = 12 + at * 4;
                    f32::from_le_bytes([record[at], record[at + 1], record[at + 2], record[at + 3]])
                };
                put([0, 3, 6].map(|at| [number(at), number(at + 1), number(at + 2)]))?;
            }
        }
        None => each_text(&bytes, put)?,
    }
    drop(bytes);
    let part = model.part(0, false, false);
    part.indices = (0..corners.len() as u32).collect();
    part.uvs = vec![[0.0; 2]; corners.len()];
    part.positions = corners;
    model.facts = facts(total);
    model.finish()
}

/// 文字的那种：`facet` 后面凑齐三个 `vertex` 就是一个三角形。`facet` 以外的不看，名字里也可以有这些词。
fn each_text(
    bytes: &[u8],
    mut put: impl FnMut([V3; 3]) -> Result<(), String>,
) -> Result<(), String> {
    let mut words = bytes
        .split(u8::is_ascii_whitespace)
        .filter(|word| !word.is_empty());
    let mut triangle = [[0.0; 3]; 3];
    let mut filled = 3;
    while let Some(word) = words.next() {
        if word.eq_ignore_ascii_case(b"facet") {
            filled = 0;
        }
        if filled == 3 || !word.eq_ignore_ascii_case(b"vertex") {
            continue;
        }
        let mut position = [f32::NAN; 3];
        for slot in &mut position {
            let word = words.next().and_then(|word| std::str::from_utf8(word).ok());
            *slot = word.and_then(|word| word.parse().ok()).unwrap_or(f32::NAN);
        }
        triangle[filled] = position;
        filled += 1;
        if filled == 3 {
            put(triangle)?;
        }
    }
    Ok(())
}
