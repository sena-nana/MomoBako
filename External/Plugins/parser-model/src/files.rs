//! 读模型和它旁边的文件。模型里写着的路径不可信：只在模型所在的文件夹和下面找，绕出去的一律不读。

use std::io::Read;
use std::path::{Component, Path, PathBuf};

use crate::model::Texture;
use momobako_mutsuki_plugin_sdk::disk;

/// 一次最多读进内存这么多。
pub const MAX_BYTES: u64 = 1024 * 1024 * 1024;
/// 一张图片文件最多这么大。
pub const MAX_PICTURE_BYTES: u64 = 128 * 1024 * 1024;

/// 整个读进来，按真正读到的字节算上限。
pub fn read(path: &Path, most: u64) -> Result<Vec<u8>, String> {
    let file = disk::open(path).map_err(|error| format!("读不出文件（{error}）"))?;
    let info = file
        .metadata()
        .map_err(|error| format!("读不出文件（{error}）"))?;
    if !info.is_file() {
        return Err("不是普通文件".into());
    }
    if info.len() > most {
        return Err("文件太大".into());
    }
    let mut bytes = Vec::with_capacity(info.len() as usize);
    let read = file.take(most + 1).read_to_end(&mut bytes);
    read.map_err(|error| format!("读不出文件（{error}）"))?;
    if bytes.len() as u64 > most {
        return Err("文件太大".into());
    }
    Ok(bytes)
}

/// 文字文件：先按 UTF-8 读，不是的当国标码，国内软件导出的旧文件多半是这个。
pub fn decode(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_string(),
        Err(_) => encoding_rs::GB18030.decode(bytes).0.into_owned(),
    }
}

/// 模型所在的文件夹。
pub struct Folder(PathBuf);

impl Folder {
    pub fn of(model: &Path) -> Self {
        Self(model.parent().unwrap_or(Path::new("")).to_path_buf())
    }

    /// 找模型引用的一个文件。
    ///
    /// 写的是绝对路径或往上走的，只取文件名在模型旁边找：很多软件会把作者电脑上的完整路径写进去，
    /// 图片其实就放在模型旁边。找到以后再把两边都化成真实路径比一次，挡住通到外面的链接。
    pub fn find(&self, written: &str) -> Option<PathBuf> {
        let path = self.0.join(tidy(written)?);
        let root = if self.0.as_os_str().is_empty() {
            Path::new(".")
        } else {
            &self.0
        };
        let (real, root) = (
            disk::canonicalize(&path).ok()?,
            disk::canonicalize(root).ok()?,
        );
        if !real.starts_with(&root) {
            eprintln!("model refers to a file outside of its folder, not read");
            return None;
        }
        disk::is_file(real).then_some(path)
    }

    /// 引用的一张图片，给回复用：叫什么、在哪里。
    pub fn texture(&self, written: &str) -> Texture {
        let name = tidy(written).unwrap_or_else(|| written.trim().to_string());
        Texture {
            name,
            path: self.find(written),
        }
    }
}

/// 把写着的路径化成文件夹里的相对路径，要绕出去的只剩文件名。不成路径的没有。
fn tidy(written: &str) -> Option<String> {
    let written = written.trim().replace('\\', "/");
    let parts = written
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect::<Vec<_>>();
    let last = *parts.last()?;
    // 冒号在 Windows 上是盘符或文件里的另一条流。
    let odd = |part: &str| part == ".." || part.contains([':', '\0']);
    let outside = written.starts_with('/') || parts.iter().any(|part| odd(part));
    if odd(last) {
        return None;
    }
    let relative = if outside {
        last.to_string()
    } else {
        parts.join("/")
    };
    let plain = |part| matches!(part, Component::Normal(_));
    Path::new(&relative)
        .components()
        .all(plain)
        .then_some(relative)
}

/// 解开网址里的 `%20` 这类写法；解出来不是 UTF-8 的照原样。
pub fn unescape(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let code = (bytes[at] == b'%')
            .then(|| bytes.get(at + 1..at + 3))
            .flatten()
            .and_then(|digits| std::str::from_utf8(digits).ok())
            .and_then(|digits| u8::from_str_radix(digits, 16).ok());
        match code {
            Some(code) => {
                out.push(code);
                at += 3;
            }
            None => {
                out.push(bytes[at]);
                at += 1;
            }
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| text.to_string())
}
