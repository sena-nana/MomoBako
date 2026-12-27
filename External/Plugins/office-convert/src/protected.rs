//! 转换以前先认出有密码的文档：交给 Office 它会弹框等人输密码，后台没有人答。
//!
//! 新格式（docx 这些）平常是 zip，加了密码才换成 OLE 复合文件，看文件头就够。老格式（doc、xls、ppt）本来就是
//! OLE，要看里面自己写的标记。只认肯定的，看不懂的照常交给转换器，由它说哪里不对。

use std::io::Read;

use super::*;

/// OLE 复合文件的开头。
const OLE_HEADER: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];

/// 有密码就返回原因。
pub(super) fn refuse_protected(path: &Path) -> Result<(), String> {
    if is_protected(path) {
        return Err("文档有密码，不能生成预览。".to_string());
    }
    Ok(())
}

/// 读不出来的不算有密码：文件打不开、格式不对都由转换器报。
fn is_protected(path: &Path) -> bool {
    let mut header = [0; OLE_HEADER.len()];
    let read = fs::File::open(path).and_then(|mut file| file.read_exact(&mut header));
    if read.is_err() || header != OLE_HEADER {
        return false;
    }
    let extension = path.extension().unwrap_or_default().to_string_lossy();
    if is_open_xml(&extension.to_ascii_lowercase()) {
        return true;
    }
    cfb::open(path).is_ok_and(|mut file| says_encrypted(&mut file))
}

/// 平常是 zip 的那些格式。
fn is_open_xml(extension: &str) -> bool {
    extension.len() == 4 && extension.ends_with(['x', 'm', 'b'])
}

/// 看老格式自己写的标记。
///
/// xls 里的加密标记不能算：只锁了结构的工作簿也用一个公开的默认密码加密，Excel 打开它不问密码。
fn says_encrypted(file: &mut cfb::CompoundFile<fs::File>) -> bool {
    // 新格式加密以后改了扩展名。
    if file.is_stream("/EncryptedPackage") {
        return true;
    }
    // Word：开头是格式标识，第 10 字节起的标志里 0x0100 是「已加密」。
    let word = start_of::<12>(file, "/WordDocument").is_some_and(|start| {
        matches!(u16::from_le_bytes([start[0], start[1]]), 0xA5EC | 0xA5DC)
            && u16::from_le_bytes([start[10], start[11]]) & 0x0100 != 0
    });
    // PowerPoint：8 字节记录头、4 字节长度之后的标识，加密的和没加密的不一样。
    let presentation = start_of::<16>(file, "/Current User")
        .is_some_and(|start| start[12..] == 0xF3D1_C4DF_u32.to_le_bytes());
    word || presentation
}

/// 一个流的开头几个字节，没有这个流或不够长时没有。
fn start_of<const N: usize>(
    file: &mut cfb::CompoundFile<fs::File>,
    stream: &str,
) -> Option<[u8; N]> {
    let mut start = [0; N];
    file.open_stream(stream)
        .and_then(|mut stream| stream.read_exact(&mut start))
        .ok()
        .map(|()| start)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn ole(path: &Path, stream: &str, content: &[u8]) {
        let mut file = cfb::create(path).expect("compound file");
        let mut inner = file.create_stream(stream).expect("stream");
        inner.write_all(content).expect("written");
        inner.flush().expect("flushed");
        drop(inner);
        file.flush().expect("saved");
    }

    fn word(flags: u16) -> Vec<u8> {
        let mut start = vec![0; 64];
        start[..2].copy_from_slice(&0xA5EC_u16.to_le_bytes());
        start[10..12].copy_from_slice(&flags.to_le_bytes());
        start
    }

    fn presentation(token: u32) -> Vec<u8> {
        let mut start = vec![0; 32];
        start[12..16].copy_from_slice(&token.to_le_bytes());
        start
    }

    #[test]
    fn only_documents_with_a_password_are_refused() {
        let root = std::env::temp_dir().join(format!("office-protected-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("workspace");
        let package = b"package".as_slice();
        for (name, stream, content, wanted) in [
            ("a.docx", "/EncryptedPackage", package.to_vec(), true),
            ("a.XLSM", "/EncryptedPackage", package.to_vec(), true),
            ("a.pptx", "/EncryptedPackage", package.to_vec(), true),
            ("renamed.doc", "/EncryptedPackage", package.to_vec(), true),
            ("locked.doc", "/WordDocument", word(0x1200 | 0x0100), true),
            ("plain.doc", "/WordDocument", word(0x1200), false),
            ("short.doc", "/WordDocument", vec![0xEC, 0xA5], false),
            (
                "locked.ppt",
                "/Current User",
                presentation(0xF3D1_C4DF),
                true,
            ),
            (
                "plain.ppt",
                "/Current User",
                presentation(0xE391_C05F),
                false,
            ),
            // 有加密标记也可能不用输密码，留给 Excel。
            ("some.xls", "/Workbook", vec![0x2F, 0, 0x36, 0], false),
        ] {
            let path = root.join(name);
            ole(&path, stream, &content);
            assert_eq!(is_protected(&path), wanted, "{name}");
        }
        for (name, content) in [
            ("zip.docx", b"PK\x03\x04 and the rest".to_vec()),
            ("empty.docx", Vec::new()),
            ("broken.doc", OLE_HEADER.to_vec()),
            ("text.doc", b"{\\rtf1 plain text}".to_vec()),
        ] {
            let path = root.join(name);
            fs::write(&path, content).expect("written");
            assert!(!is_protected(&path), "{name}");
        }
        assert!(!is_protected(&root.join("missing.doc")));
        fs::remove_dir_all(root).expect("cleanup");
    }
}
