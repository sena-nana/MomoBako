//! 打成 zip 的几种：Sketch、XD、Figma、Procreate、Krita、OpenRaster。取文件都有大小上限。

use std::borrow::Cow;
use std::io::{BufReader, Read};
use std::path::Path;

use momobako_mutsuki_plugin_sdk::disk::{self, DiskFile};
use serde_json::Value;
use zip::result::ZipError;
use zip::ZipArchive;

/// 里面最多这么多个文件。
const MAX_FILES: usize = 100_000;
/// 自带的图最多这么大（压缩着的 PNG）。
pub const MAX_PICTURE: u64 = 256 * 1024 * 1024;
/// 说明内容的 JSON 和 XML 最多这么大。
pub const MAX_TEXT: u64 = 64 * 1024 * 1024;

pub struct Package {
    archive: ZipArchive<BufReader<DiskFile>>,
}

impl Package {
    pub fn open(path: &Path) -> Result<Self, String> {
        let file = disk::open(path).map_err(|error| format!("读不出文件（{error}）"))?;
        let archive = ZipArchive::new(BufReader::new(file))
            .map_err(|error| format!("不是能识别的文件，或者已经损坏（{error}）"))?;
        if archive.len() > MAX_FILES {
            return Err("文件里的东西太多".into());
        }
        Ok(Self { archive })
    }

    pub fn names(&self) -> Vec<String> {
        self.archive
            .file_names()
            .flatten()
            .map(Cow::into_owned)
            .collect()
    }

    /// 取一个文件；没有的是 `None`，解开超过 `most` 的报错。
    pub fn find(&mut self, name: &str, most: u64) -> Result<Option<Vec<u8>>, String> {
        let entry = match self.archive.by_name(name) {
            Ok(entry) => entry,
            Err(ZipError::FileNotFound) => return Ok(None),
            Err(error) => return Err(format!("读不出 {name}（{error}）")),
        };
        let mut bytes = Vec::new();
        let read = entry.take(most + 1).read_to_end(&mut bytes);
        read.map_err(|error| format!("读不出 {name}（{error}）"))?;
        if bytes.len() as u64 > most {
            return Err(format!("{name} 太大"));
        }
        Ok(Some(bytes))
    }

    pub fn json(&mut self, name: &str) -> Result<Option<Value>, String> {
        let Some(bytes) = self.find(name, MAX_TEXT)? else {
            return Ok(None);
        };
        let read = serde_json::from_slice(&bytes);
        read.map(Some)
            .map_err(|error| format!("{name} 损坏（{error}）"))
    }

    /// 几个名字里第一个有的图。
    pub fn picture(&mut self, names: &[&str]) -> Result<Option<Vec<u8>>, String> {
        for name in names {
            if let Some(bytes) = self.find(name, MAX_PICTURE)? {
                return Ok(Some(bytes));
            }
        }
        Ok(None)
    }
}
