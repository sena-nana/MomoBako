//! Photoshop 的「描述符」：文字、智能对象、画板和填充色都用它写成一层套一层的键和值。

use crate::bytes::Bytes;

/// 最多套几层。
const MAX_DEPTH: usize = 32;

#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Number(f64),
    Text(String),
    Raw(Vec<u8>),
    List(Vec<Item>),
    Object(Vec<(Vec<u8>, Item)>),
    /// 用不着的几种。
    Other,
}

impl Item {
    pub fn get(&self, key: &[u8]) -> Option<&Self> {
        let Self::Object(items) = self else {
            return None;
        };
        let found = items.iter().find(|(name, _)| name == key);
        found.map(|(_, item)| item)
    }

    pub fn number(&self, key: &[u8]) -> Option<f64> {
        match self.get(key)? {
            Self::Number(value) => Some(*value).filter(|value| value.is_finite()),
            _ => None,
        }
    }

    pub fn text(&self, key: &[u8]) -> Option<&str> {
        match self.get(key)? {
            Self::Text(text) => Some(text),
            _ => None,
        }
    }
}

/// 开头是版本号（16）的描述符。
pub fn read(bytes: &mut Bytes) -> Result<Item, String> {
    let version = bytes.u32()?;
    if version != 16 {
        return Err(format!("不认得的描述符（{version}）"));
    }
    object(bytes, 0)
}

/// 键：长度是 0 时是四个字母，否则照长度读。
fn key<'a>(bytes: &mut Bytes<'a>) -> Result<&'a [u8], String> {
    match bytes.u32()? as usize {
        0 => bytes.take(4),
        length => bytes.take(length),
    }
}

fn object(bytes: &mut Bytes, depth: usize) -> Result<Item, String> {
    if depth > MAX_DEPTH {
        return Err("描述符套得太深".into());
    }
    bytes.unicode()?;
    key(bytes)?;
    let count = bytes.u32()?;
    let mut items = Vec::new();
    for _ in 0..count {
        let name = key(bytes)?.to_vec();
        items.push((name, value(bytes, depth)?));
    }
    Ok(Item::Object(items))
}

fn value(bytes: &mut Bytes, depth: usize) -> Result<Item, String> {
    Ok(match bytes.take(4)? {
        b"Objc" | b"GlbO" => object(bytes, depth + 1)?,
        b"VlLs" => list(bytes, depth + 1)?,
        b"doub" => Item::Number(bytes.f64()?),
        b"UntF" => {
            bytes.take(4)?;
            Item::Number(bytes.f64()?)
        }
        b"TEXT" => Item::Text(bytes.unicode()?),
        b"enum" => {
            key(bytes)?;
            let value = key(bytes)?;
            Item::Text(String::from_utf8_lossy(value).into_owned())
        }
        b"long" => Item::Number(f64::from(bytes.i32()?)),
        b"comp" => Item::Number(bytes.u64()? as i64 as f64),
        b"bool" => Item::Number(f64::from(bytes.u8()?)),
        b"tdta" | b"alis" | b"Pth " => Item::Raw(bytes.block()?.to_vec()),
        b"type" | b"GlbC" => {
            bytes.unicode()?;
            key(bytes)?;
            Item::Other
        }
        b"obj " => {
            reference(bytes)?;
            Item::Other
        }
        b"UnFl" => {
            bytes.take(4)?;
            let count = bytes.u32()? as usize;
            bytes.take(count.saturating_mul(8))?;
            Item::Other
        }
        b"ObAr" => {
            bytes.u32()?;
            object(bytes, depth + 1)?
        }
        other => {
            return Err(format!(
                "描述符里有不认得的类型（{}）",
                String::from_utf8_lossy(other)
            ))
        }
    })
}

fn list(bytes: &mut Bytes, depth: usize) -> Result<Item, String> {
    if depth > MAX_DEPTH {
        return Err("描述符套得太深".into());
    }
    let count = bytes.u32()?;
    let mut items = Vec::new();
    for _ in 0..count {
        items.push(value(bytes, depth)?);
    }
    Ok(Item::List(items))
}

/// 引用：只要知道多长，好读后面的。
fn reference(bytes: &mut Bytes) -> Result<(), String> {
    for _ in 0..bytes.u32()? {
        let kind = bytes.take(4)?;
        // 编号和次序只有一个数，别的前面都有类的名字。
        if matches!(kind, b"Idnt" | b"indx") {
            bytes.u32()?;
            continue;
        }
        bytes.unicode()?;
        key(bytes)?;
        match kind {
            b"Clss" => {}
            b"prop" => drop(key(bytes)?),
            b"rele" => drop(bytes.u32()?),
            b"name" => drop(bytes.unicode()?),
            b"Enmr" => {
                key(bytes)?;
                key(bytes)?;
            }
            _ => return Err("描述符里有不认得的引用".into()),
        }
    }
    Ok(())
}
