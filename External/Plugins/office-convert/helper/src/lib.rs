//! Office 转换插件和它的辅助进程共用的部分：一问一答的格式、路径规则、带时限地跑转换程序。
//!
//! 辅助进程只从标准输入收请求、向标准输出写回答，不监听端口。两头的管道都在插件手里，别的程序和网页发不来请求。

use std::io::{self, BufRead, Read};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub mod app_windows;
pub mod paths;
pub mod run;

/// 一行请求或回答的字节上限。里面只有几个路径和状态。
pub const MAX_LINE_BYTES: u64 = 64 * 1024;

/// 插件发给辅助进程的一行。
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum HelperRequest {
    /// 后台的 LibreOffice 能不能用。
    Health,
    /// 把一份文档转成 PDF，写进 `output_dir`。
    Convert {
        source_path: PathBuf,
        /// 源文件必须在它里面：文档所在的资源库，自检时是样本目录。
        source_root: PathBuf,
        output_dir: PathBuf,
        /// 这次转换最多用多少毫秒，到时间就停下。
        limit_ms: u64,
    },
    /// 结束后台的 LibreOffice 和辅助进程。
    Shutdown,
}

/// 辅助进程写回的一行。用不到的字段不写。
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct HelperReply {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// 这次转换走的路：`uno` 或 `cli-fallback`。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conversion_mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub soffice_pid: Option<u32>,
    pub uno_available: bool,
    pub python_valid: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub python_path: Option<PathBuf>,
}

impl HelperReply {
    pub fn failed(error: impl Into<String>) -> Self {
        Self {
            error: Some(error.into()),
            ..Self::default()
        }
    }
}

/// 读到的一行。
#[derive(Debug, PartialEq, Eq)]
pub enum Line {
    Text(String),
    /// 超过 [`MAX_LINE_BYTES`]。这一行后面的内容已经读掉，下一行照常。
    TooLong,
}

/// 读一行，超过上限的部分边读边丢，不进内存。对方关掉管道时返回空。
pub fn read_line(reader: &mut impl BufRead) -> io::Result<Option<Line>> {
    let mut line = Vec::new();
    if reader
        .by_ref()
        .take(MAX_LINE_BYTES + 1)
        .read_until(b'\n', &mut line)?
        == 0
    {
        return Ok(None);
    }
    if line.last() == Some(&b'\n') {
        line.pop();
    } else if line.len() as u64 > MAX_LINE_BYTES {
        skip_line(reader)?;
        return Ok(Some(Line::TooLong));
    }
    String::from_utf8(line)
        .map(|text| Some(Line::Text(text)))
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))
}

/// 丢掉这一行剩下的内容。
fn skip_line(reader: &mut impl BufRead) -> io::Result<()> {
    loop {
        let chunk = reader.fill_buf()?;
        if chunk.is_empty() {
            return Ok(());
        }
        let end = chunk.iter().position(|byte| *byte == b'\n');
        let taken = end.map_or(chunk.len(), |end| end + 1);
        reader.consume(taken);
        if end.is_some() {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_overlong_line_is_dropped_and_the_next_one_still_reads() {
        let mut input = vec![b'a'; MAX_LINE_BYTES as usize * 3];
        input.extend_from_slice(b"\nnext\nlast");
        let mut reader = input.as_slice();
        assert_eq!(read_line(&mut reader).unwrap(), Some(Line::TooLong));
        assert_eq!(
            read_line(&mut reader).unwrap(),
            Some(Line::Text("next".into()))
        );
        assert_eq!(
            read_line(&mut reader).unwrap(),
            Some(Line::Text("last".into()))
        );
        assert_eq!(read_line(&mut reader).unwrap(), None);
    }

    #[test]
    fn requests_keep_their_wire_shape() {
        let request: HelperRequest = serde_json::from_str(
            r#"{"op":"convert","sourcePath":"/repo/a.docx","sourceRoot":"/repo","outputDir":"/out","limitMs":5}"#,
        )
        .unwrap();
        assert!(matches!(
            request,
            HelperRequest::Convert { ref source_root, ref output_dir, .. }
                if source_root == &PathBuf::from("/repo") && output_dir == &PathBuf::from("/out")
        ));
        assert_eq!(
            serde_json::to_string(&HelperRequest::Health).unwrap(),
            r#"{"op":"health"}"#
        );
    }
}
