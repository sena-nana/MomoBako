//! AVIF 解码：容器交给 `avif-parse`，AV1 交给 rav1d（纯 Rust，不开汇编，构建不用装 nasm），
//! 这里把 YUV 平面换成 RGBA。
//!
//! 不支持动图和拼块（grid）的 AVIF，会报错。10、12 位的图按比例降到 8 位，不做 HDR 色调映射。

use std::mem::MaybeUninit;
use std::ptr::{self, NonNull};

use image::{DynamicImage, RgbaImage};
use rav1d::include::dav1d::data::Dav1dData;
use rav1d::include::dav1d::dav1d::{Dav1dContext, Dav1dSettings};
use rav1d::include::dav1d::headers::{
    DAV1D_PIXEL_LAYOUT_I400, DAV1D_PIXEL_LAYOUT_I420, DAV1D_PIXEL_LAYOUT_I422,
};
use rav1d::include::dav1d::picture::Dav1dPicture;
use rav1d::src::lib::{
    dav1d_close, dav1d_data_create, dav1d_data_unref, dav1d_default_settings, dav1d_get_picture,
    dav1d_open, dav1d_picture_unref, dav1d_send_data,
};

/// 最多这么多像素，和 `image` 默认的 512 MiB 解码上限相当。
const MAX_PIXELS: u64 = 512 * 1024 * 1024 / 4;
/// 解码线程上限。缩略图会同时解好几张，一张不占满所有核。
const MAX_THREADS: usize = 4;

/// 文件头写着 AVIF：第一个盒子是 `ftyp`，主品牌或兼容品牌里有 `avif`。
pub(super) fn is_avif(bytes: &[u8]) -> bool {
    let Some(size) = bytes.get(..4).and_then(|size| size.try_into().ok()) else {
        return false;
    };
    let end = (u32::from_be_bytes(size) as usize).min(bytes.len());
    bytes.get(4..8) == Some(b"ftyp")
        && bytes.get(8..end).is_some_and(|brands| {
            brands
                .chunks_exact(4)
                .any(|brand| brand == b"avif" || brand == b"avis")
        })
}

/// 解码并按容器里的旋转、镜像摆正。
pub(super) fn decode(bytes: &[u8]) -> Result<DynamicImage, String> {
    let file = avif_parse::read_avif(&mut &bytes[..]).map_err(|error| error.to_string())?;
    let info = file
        .primary_item_metadata()
        .map_err(|error| error.to_string())?;
    let (width, height) = (info.max_frame_width.get(), info.max_frame_height.get());
    if u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err(format!("AVIF 尺寸过大：{width}x{height}"));
    }
    let mut decoder = Decoder::open()?;
    let mut image = decoder.frame(&file.primary_item)?.to_rgba()?;
    if let Some(alpha) = &file.alpha_item {
        let alpha = decoder.frame(alpha)?;
        alpha.write_alpha(&mut image, file.premultiplied_alpha)?;
    }
    Ok(super::avif_layout::upright(
        DynamicImage::ImageRgba8(image),
        bytes,
    ))
}

/// 一个 rav1d 解码上下文，丢弃时关掉。
struct Decoder(Option<Dav1dContext>);

impl Decoder {
    fn open() -> Result<Self, String> {
        let threads = std::thread::available_parallelism().map_or(1, usize::from);
        let mut settings = MaybeUninit::<Dav1dSettings>::uninit();
        let mut context = None;
        // SAFETY: 默认设置把 `settings` 整个写好以后才读；两个指针在调用期间都有效。
        let opened = unsafe {
            dav1d_default_settings(NonNull::from(&mut settings).cast());
            let settings = settings.assume_init_mut();
            settings.n_threads = threads.min(MAX_THREADS) as _;
            // 只有一帧，不需要几帧并行。
            settings.max_frame_delay = 1;
            settings.frame_size_limit = MAX_PIXELS as _;
            dav1d_open(
                Some(NonNull::from(&mut context)),
                Some(NonNull::from(settings)),
            )
        };
        check(opened.0, "打开 AV1 解码器")?;
        Ok(Self(context))
    }

    /// 送进一项的全部数据，取出最后一帧。分层的图每层出一帧，最后一帧才完整。
    fn frame(&mut self, data: &[u8]) -> Result<Frame, String> {
        let mut input = Dav1dData::default();
        let mut last = None;
        // SAFETY: 缓冲按 `data` 的长度申请，复制不越界；`input` 在返回前一定释放（解码器收下以后它是空的）。
        unsafe {
            let buffer = dav1d_data_create(Some(NonNull::from(&mut input)), data.len());
            if buffer.is_null() {
                return Err("AVIF 解码缓冲申请失败".into());
            }
            ptr::copy_nonoverlapping(data.as_ptr(), buffer, data.len());
        }
        let sent = loop {
            // SAFETY: 上下文没有关，`input` 有效。
            let sent = unsafe { dav1d_send_data(self.0, Some(NonNull::from(&mut input))) }.0;
            if sent == 0 {
                break sent;
            }
            // 解码器还攥着上一层：取出来再送。取不出来就是真的错了。
            match self.take() {
                Ok(frame) => last = Some(frame),
                Err(_) => break sent,
            }
        };
        // SAFETY: 释放没有被收下的那部分。
        unsafe { dav1d_data_unref(Some(NonNull::from(&mut input))) };
        check(sent, "读 AV1 数据")?;
        loop {
            match self.take() {
                Ok(frame) => last = Some(frame),
                Err(code) => {
                    return last.ok_or_else(|| format!("AVIF 没有解出画面（错误 {code}）"));
                }
            }
        }
    }

    /// 取一帧；没有了或出错时交回错误码。
    fn take(&mut self) -> Result<Frame, i32> {
        let mut frame = Frame(Dav1dPicture::default());
        // SAFETY: 上下文没有关；失败时 `frame` 仍是空图，丢弃它没有副作用。
        let got = unsafe { dav1d_get_picture(self.0, Some(NonNull::from(&mut frame.0))) }.0;
        if got == 0 {
            Ok(frame)
        } else {
            Err(got as i32)
        }
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        // SAFETY: 上下文只在这里关一次；解出的帧各自持有引用，不受影响。
        unsafe { dav1d_close(Some(NonNull::from(&mut self.0))) };
    }
}

fn check(code: impl Into<i64>, step: &str) -> Result<(), String> {
    match code.into() {
        0 => Ok(()),
        code => Err(format!("{step}失败（错误 {code}）")),
    }
}

/// 解出的一帧，丢弃时还给解码器。
struct Frame(Dav1dPicture);

impl Drop for Frame {
    fn drop(&mut self) {
        // SAFETY: 每一帧只还一次；空图也允许。
        unsafe { dav1d_picture_unref(Some(NonNull::from(&mut self.0))) };
    }
}

impl Frame {
    fn size(&self) -> (usize, usize) {
        (self.0.p.w as usize, self.0.p.h as usize)
    }

    fn has_chroma(&self) -> bool {
        self.0.p.layout != DAV1D_PIXEL_LAYOUT_I400
    }

    /// 色度平面横竖各缩小几位。
    fn chroma_shift(&self) -> (usize, usize) {
        match self.0.p.layout {
            DAV1D_PIXEL_LAYOUT_I420 => (1, 1),
            DAV1D_PIXEL_LAYOUT_I422 => (1, 0),
            _ => (0, 0),
        }
    }

    /// 序列头写的 `(矩阵编号, 是否全范围)`。没有序列头时按 BT.601 限定范围。
    fn color(&self) -> (u32, bool) {
        self.0.seq_hdr.map_or((6, false), |header| {
            // SAFETY: 序列头和这一帧一起活着。
            let header = unsafe { header.as_ref() };
            (header.mtrx as u32, header.color_range != 0)
        })
    }

    /// 把一个平面的第 `y` 行读成 0 到 1 的数。`luma` 决定限定范围时用哪一组上下界。
    fn row(&self, plane: usize, y: usize, luma: bool, out: &mut [f32]) -> Result<(), String> {
        let data = self.0.data[plane].ok_or("AVIF 缺少一个颜色平面")?;
        let stride = self.0.stride[usize::from(plane != 0)];
        let bits = self.0.p.bpc as u32;
        let max = ((1_u32 << bits) - 1) as f32;
        let unit = (1_u32 << (bits - 8)) as f32;
        let (low, span) = match (self.color().1, luma) {
            (true, _) => (0.0, max),
            (false, true) => (16.0 * unit, 219.0 * unit),
            (false, false) => (16.0 * unit, 224.0 * unit),
        };
        // SAFETY: 平面至少有 `stride * 行数` 字节，`y` 和 `out` 的长度都由这一帧的尺寸算出来，不越界；
        // 超过 8 位时每个样本是对齐的 u16。
        unsafe {
            let start = data.as_ptr().cast::<u8>().offset(stride * y as isize);
            if bits == 8 {
                let row = std::slice::from_raw_parts(start, out.len());
                for (out, value) in out.iter_mut().zip(row) {
                    *out = (f32::from(*value) - low) / span;
                }
            } else {
                let row = std::slice::from_raw_parts(start.cast::<u16>(), out.len());
                for (out, value) in out.iter_mut().zip(row) {
                    *out = (f32::from(*value) - low) / span;
                }
            }
        }
        Ok(())
    }

    /// YUV 换成 RGBA，透明度先填满。
    ///
    /// 一般矩阵由红、蓝两个亮度系数 `kr`、`kb` 决定：`R = Y + 2(1-kr)·V`，`B = Y + 2(1-kb)·U`，
    /// 绿色由亮度式反推。色度按最近的样本放大。编号 0 是直接存 GBR，8 是 YCgCo。
    fn to_rgba(&self) -> Result<RgbaImage, String> {
        let (width, height) = self.size();
        let (shift_x, shift_y) = self.chroma_shift();
        let (matrix, _) = self.color();
        let (kr, kb) = match matrix {
            1 => (0.2126, 0.0722),
            4 => (0.30, 0.11),
            7 => (0.212, 0.087),
            9 | 10 => (0.2627, 0.0593),
            _ => (0.299, 0.114),
        };
        let chroma_width = (width + shift_x) >> shift_x;
        let mut luma = vec![0.0_f32; width];
        let (mut first, mut second) = (vec![0.5_f32; chroma_width], vec![0.5_f32; chroma_width]);
        let mut pixels = Vec::with_capacity(width * height * 4);
        for y in 0..height {
            self.row(0, y, true, &mut luma)?;
            if self.has_chroma() && y & ((1 << shift_y) - 1) == 0 {
                // 直接存 GBR 时，三个平面都用亮度的上下界。
                self.row(1, y >> shift_y, matrix == 0, &mut first)?;
                self.row(2, y >> shift_y, matrix == 0, &mut second)?;
            }
            for (x, luma) in luma.iter().copied().enumerate() {
                let (u, v) = (first[x >> shift_x], second[x >> shift_x]);
                let (cb, cr) = (u - 0.5, v - 0.5);
                let color = match matrix {
                    _ if !self.has_chroma() => [luma; 3],
                    0 => [v, luma, u],
                    8 => [luma - cb + cr, luma + cb, luma - cb - cr],
                    _ => {
                        let red = luma + 2.0 * (1.0 - kr) * cr;
                        let blue = luma + 2.0 * (1.0 - kb) * cb;
                        [red, (luma - kr * red - kb * blue) / (1.0 - kr - kb), blue]
                    }
                };
                pixels.extend(color.map(to_byte));
                pixels.push(255);
            }
        }
        RgbaImage::from_raw(width as u32, height as u32, pixels)
            .ok_or_else(|| "AVIF 画面尺寸对不上".to_string())
    }

    /// 把这一帧的亮度写成 `image` 的透明度。`premultiplied` 时颜色先除回去。
    fn write_alpha(&self, image: &mut RgbaImage, premultiplied: bool) -> Result<(), String> {
        let (width, height) = self.size();
        if (width as u32, height as u32) != image.dimensions() {
            return Err("AVIF 的透明通道和画面尺寸不一样".into());
        }
        let mut row = vec![0.0_f32; width];
        for (y, pixels) in image.rows_mut().enumerate() {
            self.row(0, y, true, &mut row)?;
            for (pixel, alpha) in pixels.zip(&row) {
                pixel.0[3] = to_byte(*alpha);
                if premultiplied && *alpha > 0.0 {
                    for channel in &mut pixel.0[..3] {
                        *channel = (f32::from(*channel) / alpha).round().min(255.0) as u8;
                    }
                }
            }
        }
        Ok(())
    }
}

fn to_byte(value: f32) -> u8 {
    (value * 255.0).round().clamp(0.0, 255.0) as u8
}
