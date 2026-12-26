//! 同步时填的资料：数出来的情况换成元数据字段。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{Instant, SystemTime};

use momobako_mutsuki_plugin_sdk::candidates::{put_list, put_number, put_text};
use serde_json::{json, Map, Value};

use crate::model::{Facts, Up};
use crate::{fbx, gltf, obj, ply, stl, threemf, Format};

/// 文件读不出来时说的，`files.rs` 用的也是这几个字开头。
const UNREADABLE: &str = "读不出文件";
/// 为了量大小去读几何的文件最多这么大，再大的不写大小。
const MAX_MEASURED_BYTES: u64 = 64 * 1024 * 1024;

/// 读一份文件的资料。读不了的记住原因，文件没变时不再读：每次同步都会再问一遍，大文件读一遍要好几秒。
/// 插件重启后会再试一次。
pub fn read(format: Format, path: &Path) -> Result<Map<String, Value>, String> {
    type Refused = HashMap<(PathBuf, u64, Option<SystemTime>), String>;
    static REFUSED: LazyLock<Mutex<Refused>> = LazyLock::new(Mutex::default);
    let info = std::fs::metadata(path).map_err(|error| format!("{UNREADABLE}（{error}）"))?;
    let key = (path.to_path_buf(), info.len(), info.modified().ok());
    let refused = || REFUSED.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(reason) = refused().get(&key) {
        return Err(reason.clone());
    }
    let read = read_file(format, path);
    // 被别的程序占着、没有权限这些过一会儿就好，不记。
    if let Some(reason) = read
        .as_ref()
        .err()
        .filter(|reason| !reason.starts_with(UNREADABLE))
    {
        refused().insert(key, reason.clone());
    }
    read
}

/// 能只读头的只读头。
fn read_file(format: Format, path: &Path) -> Result<Map<String, Value>, String> {
    let now = Instant::now();
    let facts = match format {
        Format::Gltf | Format::Glb | Format::Vrm => scene_facts(path)?,
        Format::Fbx => fbx::read(path, None, now)?.facts,
        Format::Obj => obj::read(path, false, None, now)?.facts,
        Format::Stl => stl::count(path)?,
        Format::Ply => ply::read(path, false, None, now)?.facts,
        Format::ThreeMf => threemf::read(path)?.facts,
    };
    Ok(fields(format, &facts))
}

/// glTF 一家只读 JSON。有骨骼或斜着放的网格，只看包围盒量不准，文件不大时再读一遍几何来量。
fn scene_facts(path: &Path) -> Result<Facts, String> {
    let mut facts = gltf::Document::read(path, false)?.facts()?;
    let small = std::fs::metadata(path).is_ok_and(|info| info.len() <= MAX_MEASURED_BYTES);
    if facts.size.is_none() && facts.triangles > 0 && small {
        let measured = gltf::Document::read(path, true)
            .and_then(|document| document.model(None, Instant::now()));
        match measured {
            Ok(model) => facts.size = model.facts.size,
            Err(error) => eprintln!("model not measured: {error}"),
        }
    }
    Ok(facts)
}

fn fields(format: Format, facts: &Facts) -> Map<String, Value> {
    let mut fields = Map::new();
    put_text(&mut fields, "title", &facts.title);
    put_text(&mut fields, "license", &facts.license);
    put_text(&mut fields, "format", format.name());
    // 没有面也写零：有这个字段就不会每次同步再读一遍。
    fields.insert("polygonCount".into(), json!(facts.triangles));
    fields.insert("vertexCount".into(), json!(facts.vertices));
    let textures = facts.textures.len() + facts.embedded_textures;
    for (key, count) in [
        ("materials", facts.materials),
        ("textures", textures),
        ("animations", facts.animation_count),
    ] {
        put_number(&mut fields, key, Some(count as u64));
    }
    if let Some(rigged) = facts.rigged {
        fields.insert("rigged".into(), json!(rigged));
    }
    // 有名字的写名字，没有的留着数量。
    put_list(&mut fields, "animations", facts.animations.iter().cloned());
    put_text(&mut fields, "unit", facts.unit);
    if let Some((size, metres)) = facts.size.zip(facts.metres) {
        put_text(
            &mut fields,
            "dimensions",
            &dimensions(size, facts.up, metres),
        );
    }
    fields
}

/// 宽 × 深 × 高，写成人读得顺的单位：两米以上用米，一厘米以下用毫米，其余用厘米。
pub fn dimensions(size: [f32; 3], up: Up, metres: f64) -> String {
    let [x, y, z] = size.map(|value| f64::from(value) * metres);
    let sides = match up {
        Up::Y => [x, z, y],
        Up::Z => [x, y, z],
    };
    let longest = sides.into_iter().fold(0.0, f64::max);
    let (unit, by) = if longest >= 2.0 {
        ("米", 1.0)
    } else if longest >= 0.01 {
        ("厘米", 100.0)
    } else {
        ("毫米", 1000.0)
    };
    // 十以上取整，十以下留一位小数，不到一的留两位。
    let written = sides.map(|side| {
        let side = side * by;
        let places = match side {
            _ if side >= 10.0 => 0,
            _ if side >= 1.0 => 1,
            _ => 2,
        };
        let text = format!("{side:.places$}");
        if text.contains('.') {
            text.trim_end_matches('0').trim_end_matches('.').to_string()
        } else {
            text
        }
    });
    format!("{} {unit}", written.join(" × "))
}
