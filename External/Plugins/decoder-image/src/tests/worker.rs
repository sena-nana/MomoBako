//! 工作进程：坏文件、超时和找不到文件都只是这一张解不开，下一张照常。

use std::path::{Path, PathBuf};
use std::time::Duration;

use momobako_decoder_image::worker::{
    decode_in_worker, encode_in_worker, DecodeRequest, Decoded, EncodeRequest, TIME_LIMIT,
};

const HEIC: &[u8] = include_bytes!("fixtures/plain.heic");
const AVIF: &[u8] = include_bytes!("fixtures/clear.avif");

fn runner() -> &'static Path {
    Path::new(env!("CARGO_BIN_EXE_momobako_decoder_image_runner"))
}

struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("momobako-worker-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn decode(&self, name: &str, bytes: &[u8], limit: Duration) -> Result<Decoded, String> {
        let request = DecodeRequest {
            absolute_path: self.0.join(name),
            max_edge: 4096,
            output_path: self.0.join("out"),
        };
        std::fs::write(&request.absolute_path, bytes).unwrap();
        decode_in_worker(runner(), &request, limit)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn a_photo_is_decoded_in_its_own_process() {
    let folder = Folder::new("good");
    let decoded = folder.decode("好.heic", HEIC, TIME_LIMIT).unwrap();
    assert_eq!((decoded.width, decoded.height), (64, 48));
    assert!(std::fs::read(folder.0.join("out"))
        .unwrap()
        .starts_with(b"\x89PNG"));
}

/// 逐处写坏一个字节，再截断。有的会让 rav1d 直接结束进程，每一次都要有交代，不能把调用方带倒。
#[test]
fn damaged_files_only_cost_their_own_worker() {
    let folder = Folder::new("bad");
    for (name, good) in [("坏.avif", AVIF), ("坏.heic", HEIC)] {
        for step in 0..40 {
            let mut bytes = good.to_vec();
            let at = step * bytes.len() / 40;
            bytes[at] ^= 0x5A;
            if let Err(error) = folder.decode(name, &bytes, TIME_LIMIT) {
                assert!(!error.is_empty());
            }
            let cut = &good[..at];
            // 截到只剩尾巴几个字节没有时，有的解码器还能给出画面。
            let _ = folder.decode(name, cut, TIME_LIMIT);
        }
    }
    assert!(folder.decode("空.heic", b"", TIME_LIMIT).is_err());
    assert!(folder.decode("好.heic", HEIC, TIME_LIMIT).is_ok());
}

/// 不出声的工作进程到时限就结束。
#[test]
fn a_worker_that_takes_too_long_is_stopped() {
    let folder = Folder::new("slow");
    let error = folder.decode("慢.heic", HEIC, Duration::ZERO).unwrap_err();
    assert!(error.contains("还没解完"), "{error}");
}

/// 宿主备好的 PNG 写成 TIFF，读回来像素不变。
#[test]
fn a_picture_is_written_as_tiff() {
    let folder = Folder::new("tiff");
    let picture = image::RgbaImage::from_fn(30, 20, |x, y| {
        image::Rgba([x as u8 * 8, y as u8 * 12, 90, 200])
    });
    let source = folder.0.join("图.png");
    picture.save(&source).unwrap();
    let mut request = EncodeRequest {
        absolute_path: source,
        format: "tiff".into(),
        output_path: folder.0.join("out"),
    };
    let written = encode_in_worker(runner(), &request, TIME_LIMIT).unwrap();
    assert_eq!((written.width, written.height), (30, 20));
    let bytes = std::fs::read(&request.output_path).unwrap();
    let back = image::load_from_memory_with_format(&bytes, image::ImageFormat::Tiff).unwrap();
    assert_eq!(back.into_rgba8(), picture);
    request.format = "psd".into();
    let error = encode_in_worker(runner(), &request, TIME_LIMIT).unwrap_err();
    assert!(error.contains("psd"));
}
