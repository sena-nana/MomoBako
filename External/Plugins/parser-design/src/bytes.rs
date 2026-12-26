//! 照次序读二进制内容，读过头就报错，不会越界。PSD 和 XCF 都是大端。

pub const SHORT: &str = "文件不完整";

#[derive(Clone, Copy)]
pub struct Bytes<'a>(pub &'a [u8]);

impl<'a> Bytes<'a> {
    pub fn take(&mut self, count: usize) -> Result<&'a [u8], String> {
        let (taken, rest) = self.0.split_at_checked(count).ok_or(SHORT)?;
        self.0 = rest;
        Ok(taken)
    }

    pub fn array<const N: usize>(&mut self) -> Result<[u8; N], String> {
        let taken = self.take(N)?;
        taken.try_into().map_err(|_| SHORT.into())
    }

    pub fn u8(&mut self) -> Result<u8, String> {
        Ok(self.array::<1>()?[0])
    }

    pub fn u16(&mut self) -> Result<u16, String> {
        self.array().map(u16::from_be_bytes)
    }

    pub fn u32(&mut self) -> Result<u32, String> {
        self.array().map(u32::from_be_bytes)
    }

    pub fn i32(&mut self) -> Result<i32, String> {
        self.array().map(i32::from_be_bytes)
    }

    pub fn u64(&mut self) -> Result<u64, String> {
        self.array().map(u64::from_be_bytes)
    }

    pub fn f64(&mut self) -> Result<f64, String> {
        self.array().map(f64::from_be_bytes)
    }

    /// 前面四个字节是长度的一段。
    pub fn block(&mut self) -> Result<&'a [u8], String> {
        let length = self.u32()? as usize;
        self.take(length)
    }

    /// 前面四个字节是字数的 UTF-16 文字，去掉末尾的 0。
    pub fn unicode(&mut self) -> Result<String, String> {
        let count = self.u32()? as usize;
        let units = self.take(count.checked_mul(2).ok_or(SHORT)?)?;
        let text = encoding_rs::UTF_16BE.decode_without_bom_handling(units).0;
        Ok(text.trim_end_matches('\0').to_string())
    }

    /// 前面一个字节是长度的文字。
    pub fn pascal(&mut self) -> Result<&'a [u8], String> {
        let length = usize::from(self.u8()?);
        self.take(length)
    }
}
