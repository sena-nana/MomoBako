//! 钥匙文件的读写：Windows 上用当前用户的数据保护加密，别的系统只许文件的主人读。

use std::fs;
use std::io;
use std::path::Path;

/// 先写到旁边再换过去，中途断电不会留下半份。
pub(super) fn write(path: &Path, plain: &[u8]) -> io::Result<()> {
    let sealed = seal(plain)?;
    let staged = path.with_extension("tmp");
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&staged)?;
    io::Write::write_all(&mut file, &sealed)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&staged, path)
}

/// 解开的内容。读不到和解不开（登录状态还没好、换了用户）都可能过后又好，不返回 `InvalidData`；
/// 那一种只给确定坏了的：不是系统加密出来的，或者系统说内容被改过。
pub(super) fn read(path: &Path) -> io::Result<Vec<u8>> {
    open(fs::read(path)?)
}

#[cfg(not(windows))]
fn seal(plain: &[u8]) -> io::Result<Vec<u8>> {
    Ok(plain.to_vec())
}

#[cfg(not(windows))]
fn open(sealed: Vec<u8>) -> io::Result<Vec<u8>> {
    Ok(sealed)
}

#[cfg(windows)]
fn seal(plain: &[u8]) -> io::Result<Vec<u8>> {
    data_protection(plain, true)
}

#[cfg(windows)]
fn open(sealed: Vec<u8>) -> io::Result<Vec<u8>> {
    data_protection(&sealed, false).map_err(|error| {
        let kind = match is_damaged(&sealed, error.raw_os_error()) {
            true => io::ErrorKind::InvalidData,
            false => io::ErrorKind::Other,
        };
        io::Error::new(kind, format!("解不开：{error}"))
    })
}

/// 解不开的内容是不是坏了，再等也不会好。`code` 是系统给的错误号。
///
/// 系统加密出来的开头总是版本号和默认提供者的编号，不是这样就不是它写的，或者只剩了一截。开头对的看错误号：
/// 校验对不上时是 `ERROR_INVALID_DATA`；钥匙还没载入、换了用户或电脑是别的号，那些不算。
#[cfg(any(windows, test))]
fn is_damaged(sealed: &[u8], code: Option<i32>) -> bool {
    const HEAD: [u8; 20] = [
        1, 0, 0, 0, 0xd0, 0x8c, 0x9d, 0xdf, 0x01, 0x15, 0xd1, 0x11, 0x8c, 0x7a, 0x00, 0xc0, 0x4f,
        0xc2, 0x97, 0xeb,
    ];
    const ERROR_INVALID_DATA: i32 = 13;
    !sealed.starts_with(&HEAD) || code == Some(ERROR_INVALID_DATA)
}

/// 调系统的数据保护：钥匙跟着 Windows 用户走，别的用户和别的电脑解不开。
#[cfg(windows)]
fn data_protection(input: &[u8], protect: bool) -> io::Result<Vec<u8>> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    let source = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(input.len())
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidInput, error))?,
        pbData: input.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: null_mut(),
    };
    // SAFETY: 输入指针和长度来自同一个切片，系统只读它；成功时输出由系统分配，复制以后用 LocalFree 还掉。
    unsafe {
        let done = if protect {
            CryptProtectData(
                &source,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &source,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if done == 0 {
            return Err(io::Error::last_os_error());
        }
        let bytes = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        LocalFree(output.pbData.cast());
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 坏了的和暂时解不开的分得开：钥匙还没好、找不到钥匙、换了用户都不算坏。
    #[test]
    fn only_a_damaged_file_counts_as_damaged() {
        const NOT_FOUND: i32 = 2;
        const DENIED: i32 = 5;
        const BAD_KEY_STATE: i32 = 0x8009_000B_u32 as i32;
        let head = [
            1, 0, 0, 0, 0xd0, 0x8c, 0x9d, 0xdf, 1, 0x15, 0xd1, 0x11, 0x8c, 0x7a, 0, 0xc0, 0x4f,
            0xc2, 0x97, 0xeb,
        ];
        let sealed = [&head[..], b"rest"].concat();
        for code in [NOT_FOUND, DENIED, BAD_KEY_STATE] {
            assert!(!is_damaged(&sealed, Some(code)), "{code}");
            for broken in [&b"broken"[..], b"", &head[..10]] {
                assert!(is_damaged(broken, Some(code)), "{broken:?}");
            }
        }
        assert!(is_damaged(&sealed, Some(13)));
    }
}
