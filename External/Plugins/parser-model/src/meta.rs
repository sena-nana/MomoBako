//! 同步时填的资料：数出来的情况换成元数据字段。

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{Instant, SystemTime};

use momobako_mutsuki_plugin_sdk::candidates::{put_list, put_number, put_text, read_once, Unread};
use momobako_mutsuki_plugin_sdk::disk;
use serde_json::{json, Map, Value};

use crate::model::{Facts, Up};
use crate::{fbx, gltf, obj, ply, stl, threemf, Format};

/// 为了量大小去读几何的文件最多这么大，再大的不写大小。
const MAX_MEASURED_BYTES: u64 = 64 * 1024 * 1024;

/// 读一份文件的资料，坏的不反复读：大文件读一遍要好几秒。
pub fn read(format: Format, path: &Path) -> Result<Map<String, Value>, Unread> {
    read_once(path, || read_file(format, path))
}

/// 这种格式里要靠旁边的文件才说得出的字段：glTF 的大小有时要读 `.bin`，OBJ 的贴图写在 MTL 里。
/// 别的格式没有：FBX 和 PLY 的贴图数按文件里写的数，图在不在旁边都一样。
pub fn from_beside(format: Format) -> Option<&'static str> {
    match format {
        Format::Gltf | Format::Glb | Format::Vrm => Some("dimensions"),
        Format::Obj => Some("textures"),
        Format::Fbx | Format::Stl | Format::Ply | Format::ThreeMf => None,
    }
}

/// 读过的模型，旁边增减了文件以后再看能不能补上 [`from_beside`] 那一项。只交回那一项：别的字段空着，
/// 是用户清掉的。旁边补不了什么的不重读几何。
pub fn complete(format: Format, path: &Path) -> Result<Map<String, Value>, Unread> {
    let nothing = match format {
        Format::Obj => looked_through().contains(&mark(path)),
        // 只读开头的 JSON 就知道。
        _ => gltf::Document::read(path, false).is_ok_and(|it| !it.has_outside_buffers()),
    };
    if nothing {
        return Ok(Map::new());
    }
    let mut fields = read(format, path)?;
    fields.retain(|key, _| Some(key.as_str()) == from_beside(format));
    Ok(fields)
}

/// 一个文件当时的样子。
type Mark = (PathBuf, Option<(u64, Option<SystemTime>)>);

/// 要用的材质库都读到了的 OBJ：贴图数不会再变，文件没变就不用整个重读。插件重启后会再看一次。
fn looked_through() -> std::sync::MutexGuard<'static, HashSet<Mark>> {
    static KNOWN: LazyLock<Mutex<HashSet<Mark>>> = LazyLock::new(Mutex::default);
    KNOWN.lock().unwrap_or_else(PoisonError::into_inner)
}

fn mark(path: &Path) -> Mark {
    let info = disk::metadata(path).ok();
    let seen = info.map(|info| (info.len(), info.modified().ok()));
    (path.to_path_buf(), seen)
}

fn obj_facts(path: &Path) -> Result<Facts, String> {
    /// 记这么多就清空重来。
    const MOST: usize = 50_000;
    let mark = mark(path);
    let facts = obj::read(path, false, None, Instant::now())?.facts;
    if !facts.waiting && mark.1.is_some() {
        let mut known = looked_through();
        if known.len() >= MOST {
            known.clear();
        }
        known.insert(mark);
    }
    Ok(facts)
}

/// 能只读头的只读头。
fn read_file(format: Format, path: &Path) -> Result<Map<String, Value>, String> {
    let now = Instant::now();
    let facts = match format {
        Format::Gltf | Format::Glb | Format::Vrm => scene_facts(path)?,
        Format::Fbx => fbx::read(path, None, now)?.facts,
        Format::Obj => obj_facts(path)?,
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
    // 没有面也写零：有这个字段就是读过了。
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
