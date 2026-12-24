//! 封面和歌词的读取测试。样本是真的 FLAC，标签由测试写进去。

use super::*;
use lofty::config::WriteOptions;
use lofty::picture::{MimeType, Picture};
use lofty::tag::{Tag, TagExt, TagType};

const TONE: &[u8] = include_bytes!("../../../../src-nana/tests/fixtures/tone.flac");

fn png(color: [u8; 3]) -> Vec<u8> {
    let mut bytes = Vec::new();
    image::RgbImage::from_pixel(8, 8, image::Rgb(color))
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .expect("写图");
    bytes
}

fn color(path: &Path) -> Option<[u8; 3]> {
    cover_image(path)
        .expect("封面")
        .map(|image| image.to_rgb8().get_pixel(4, 4).0)
}

fn folder(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("momobako-cover-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).expect("目录");
    root
}

/// 自带的封面优先，其次是文件夹里的，按名字的先后；认不出的格式也能用文件夹里的。
#[test]
fn covers_come_from_the_file_then_from_its_folder() {
    let root = folder("order");
    let song = root.join("歌.flac");
    fs::write(&song, TONE).expect("歌");
    assert_eq!(color(&song), None);

    fs::write(root.join("Folder.PNG"), png([0, 0, 255])).expect("图");
    assert_eq!(color(&song), Some([0, 0, 255]));
    fs::write(root.join("cover.png"), png([0, 255, 0])).expect("图");
    assert_eq!(color(&song), Some([0, 255, 0]));
    let other = root.join("别的.wma");
    fs::write(&other, b"0&\xb2u\x8ef\xcf\x11").expect("歌");
    assert_eq!(color(&other), Some([0, 255, 0]));

    let mut tag = Tag::new(TagType::VorbisComments);
    for (kind, bytes) in [
        (PictureType::Artist, png([9, 9, 9])),
        (PictureType::CoverFront, png([255, 0, 0])),
    ] {
        tag.push_picture(Picture::new_unchecked(
            kind,
            Some(MimeType::Png),
            None,
            bytes,
        ));
    }
    tag.insert_text(ItemKey::Lyrics, "[00:01.00]第一句".into());
    tag.save_to_path(&song, WriteOptions::default())
        .expect("写标签");
    assert_eq!(color(&song), Some([255, 0, 0]));
    assert_eq!(
        embedded_lyrics(&song).expect("歌词").as_deref(),
        Some("[00:01.00]第一句")
    );
    let _ = fs::remove_dir_all(root);
}

/// 坏文件报原因，不 panic；自带的封面坏了改用文件夹里的。
#[test]
fn broken_covers_fall_back_or_say_why() {
    let root = folder("broken");
    let song = root.join("歌.flac");
    fs::write(&song, TONE).expect("歌");
    let mut tag = Tag::new(TagType::VorbisComments);
    tag.push_picture(Picture::new_unchecked(
        PictureType::CoverFront,
        Some(MimeType::Png),
        None,
        b"broken".to_vec(),
    ));
    tag.save_to_path(&song, WriteOptions::default())
        .expect("写标签");
    assert!(cover_image(&song).is_err());
    let cut = root.join("断.flac");
    fs::write(&cut, &TONE[..20]).expect("歌");
    assert!(cover_image(&cut).is_err());
    fs::write(root.join("cover.png"), png([0, 255, 0])).expect("图");
    assert_eq!(color(&song), Some([0, 255, 0]));
    assert_eq!(color(&cut), Some([0, 255, 0]));
    let _ = fs::remove_dir_all(root);
}
