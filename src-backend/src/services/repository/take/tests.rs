//! 取用从描述到写好的文件：同名、取消、失败、越界、盘不够、转格式和暂存。

use super::super::test_support::{
    create_repository_without_initial_sync, create_test_state, put_test_metadata,
};
use super::*;
use image::{DynamicImage, GenericImageView, ImageEncoder, Rgb, RgbImage, Rgba, RgbaImage};

const RED: Rgb<u8> = Rgb([220, 30, 30]);
const BLUE: Rgb<u8> = Rgb([30, 30, 220]);

struct Shelf {
    state: RepositoryState,
    root: PathBuf,
    library: PathBuf,
    repo_id: String,
}

impl Drop for Shelf {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

impl Shelf {
    fn new(label: &str, files: &[(&str, &[u8])]) -> Self {
        let (state, root, library, _) = create_test_state(label);
        for (name, bytes) in files {
            let file = library.join(name);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, bytes).unwrap();
        }
        let repo_id = create_repository_without_initial_sync(&state, &library);
        let request = SyncRequest {
            repo_id: repo_id.clone(),
        };
        state.sync_repository(request).unwrap();
        Self {
            state,
            root,
            library,
            repo_id,
        }
    }

    fn out(&self) -> PathBuf {
        self.root.join("桌面").join("交付")
    }

    fn folder(&self) -> TakeTarget {
        TakeTarget::Folder {
            path: self.out().display().to_string(),
            naming: TakeNaming::Original,
            metadata: false,
        }
    }

    fn request(&self, paths: &[&str], target: TakeTarget) -> TakeRequest {
        let items = paths.iter().map(|path| TakeItem {
            path: path.to_string(),
            download: None,
        });
        TakeRequest {
            repo_id: self.repo_id.clone(),
            items: items.collect(),
            convert: None,
            picture: false,
            target,
        }
    }

    fn run(&self, request: TakeRequest) -> Result<TakeResponse, String> {
        self.run_with(request, &NeverCancelled, None)
    }

    fn run_with(
        &self,
        request: TakeRequest,
        cancellation: &dyn CancellationCheck,
        free: Option<u64>,
    ) -> Result<TakeResponse, String> {
        Take {
            state: &self.state,
            cancellation,
            report: &|_| {},
            free_bytes: &|_| free,
        }
        .run(request)
    }

    fn convert(&self, path: &str, convert: TakeConvert) -> Result<TakeResponse, String> {
        let mut request = self.request(&[path], self.folder());
        request.convert = Some(convert);
        self.run(request)
    }

    fn staged(&self) -> usize {
        fs::read_dir(self.state.root_path().join("take")).map_or(0, |found| found.count())
    }
}

fn to(format: &str) -> TakeConvert {
    TakeConvert {
        format: Some(format.to_string()),
        plugin_id: None,
        max_edge: None,
        quality: None,
    }
}

fn encoded(image: DynamicImage, format: image::ImageFormat) -> Vec<u8> {
    let mut bytes = Vec::new();
    image
        .write_to(&mut std::io::Cursor::new(&mut bytes), format)
        .unwrap();
    bytes
}

/// 左红右蓝。
fn halves(width: u32, height: u32) -> DynamicImage {
    DynamicImage::ImageRgb8(RgbImage::from_fn(width, height, |x, _| {
        match x < width / 2 {
            true => RED,
            false => BLUE,
        }
    }))
}

fn near(pixel: Rgba<u8>, color: [u8; 3]) -> bool {
    let pairs = pixel.0.iter().zip(color);
    pairs
        .into_iter()
        .all(|(left, right)| left.abs_diff(right) < 30)
}

fn names(folder: &Path) -> Vec<String> {
    let mut names = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().to_string())
        .collect::<Vec<_>>();
    names.sort();
    names
}

#[test]
fn exporting_never_touches_files_that_are_there() {
    let shelf = Shelf::new(
        "take-names",
        &[
            ("a.txt", b"one"),
            ("x/a.txt", b"two"),
            ("x/深/b.txt", b"three"),
        ],
    );
    fs::create_dir_all(shelf.out()).unwrap();
    fs::write(shelf.out().join("a.txt"), "用户的").unwrap();
    let request = shelf.request(&["a.txt", "x/a.txt", "x"], shelf.folder());
    let done = shelf.run(request.clone()).unwrap();
    assert_eq!(
        names(&shelf.out()),
        ["a (2).txt", "a (3).txt", "a.txt", "x"]
    );
    let read = |name: &str| fs::read_to_string(shelf.out().join(name)).unwrap();
    assert_eq!(read("a.txt"), "用户的");
    assert_eq!(
        (read("a (2).txt"), read("a (3).txt")),
        ("one".into(), "two".into())
    );
    assert_eq!(read("x/深/b.txt"), "three");
    assert_eq!((done.files.len(), done.bytes), (4, 14));
    assert_eq!(done.files[3].source, "x/深/b.txt");

    // 同样的再来一次，文件夹也加数字，不混进上次的里面。
    shelf.run(request).unwrap();
    assert!(shelf.out().join("x (2)/a.txt").is_file());
    assert_eq!(names(&shelf.out().join("x")), ["a.txt", "深"]);
    assert_eq!(shelf.staged(), 0);
}

#[test]
fn numbering_follows_the_order_of_the_choice() {
    let shelf = Shelf::new(
        "take-numbers",
        &[("b.txt", b"b"), ("a.txt", b"a"), ("f/c.txt", b"c")],
    );
    let target = |naming| TakeTarget::Folder {
        path: shelf.out().display().to_string(),
        naming,
        metadata: false,
    };
    let items = ["b.txt", "a.txt", "f"];
    shelf
        .run(shelf.request(&items, target(TakeNaming::Numbered)))
        .unwrap();
    assert_eq!(names(&shelf.out()), ["01.txt", "02.txt", "03"]);
    assert_eq!(fs::read(shelf.out().join("01.txt")).unwrap(), b"b");
    assert!(shelf.out().join("03/c.txt").is_file());
    fs::remove_dir_all(shelf.out()).unwrap();
    shelf
        .run(shelf.request(&items, target(TakeNaming::NumberedOriginal)))
        .unwrap();
    assert_eq!(names(&shelf.out()), ["01 b.txt", "02 a.txt", "03 f"]);
}

#[test]
fn an_archive_holds_the_files_and_what_is_known_about_them() {
    let shelf = Shelf::new(
        "take-archive",
        &[("图/a.txt", b"one"), ("a.txt", b"two"), ("A.md", b"")],
    );
    let ids = shelf
        .state
        .asset_ids_at(&shelf.repo_id, &["a.txt".to_string()])
        .unwrap();
    let repo = shelf.state.load_repository_record(&shelf.repo_id).unwrap();
    let summary = &repo.summary;
    let connection = shelf
        .state
        .open_repository_connection(&summary.repo_id, &summary.path, &repo.backend_record)
        .unwrap();
    for (key, value) in [
        ("rating", serde_json::json!(4)),
        ("sourceUrl", serde_json::json!("https://example.com/a")),
    ] {
        put_test_metadata(&connection, &ids["a.txt"], key, &value).unwrap();
    }
    drop(connection);
    let place = shelf.out().join("交付.zip");
    fs::create_dir_all(shelf.out()).unwrap();
    fs::write(&place, "用户的").unwrap();
    let target = TakeTarget::Archive {
        path: place.display().to_string(),
        naming: TakeNaming::Original,
        metadata: true,
    };
    let done = shelf
        .run(shelf.request(&["a.txt", "图/a.txt", "图"], target))
        .unwrap();
    assert_eq!(fs::read_to_string(&place).unwrap(), "用户的");
    let made = PathBuf::from(done.output.unwrap());
    assert_eq!(made, shelf.out().join("交付 (2).zip"));
    let mut archive = zip::ZipArchive::new(File::open(made).unwrap()).unwrap();
    let packed = (0..archive.len())
        .map(|index| archive.by_index(index).unwrap().name().unwrap().to_string())
        .collect::<Vec<_>>();
    assert_eq!(packed, ["a.txt", "a (2).txt", "图/a.txt", "素材信息.json"]);
    let details: serde_json::Value =
        serde_json::from_reader(archive.by_name("素材信息.json").unwrap()).unwrap();
    let first = &details["files"][0];
    assert_eq!(
        (&first["file"], &first["rating"]),
        (&"a.txt".into(), &4.into())
    );
    assert_eq!(first["sourceUrl"], "https://example.com/a");
}

#[test]
fn the_whole_library_goes_without_its_own_data() {
    let shelf = Shelf::new("take-library", &[("a.txt", b"one"), ("f/b.txt", b"two")]);
    let done = shelf.run(shelf.request(&[""], shelf.folder())).unwrap();
    assert_eq!(done.files.len(), 2);
    let [top] = &names(&shelf.out())[..] else {
        panic!("只有一个以资源库命名的文件夹")
    };
    assert_eq!(names(&shelf.out().join(top)), ["a.txt", "f"]);
    let staging = shelf.request(&[""], TakeTarget::Staging);
    assert!(shelf.run(staging).is_err());
}

struct StopAt(std::sync::atomic::AtomicUsize);

impl CancellationCheck for StopAt {
    fn is_cancelled(&self) -> bool {
        self.0
            .fetch_update(
                std::sync::atomic::Ordering::AcqRel,
                std::sync::atomic::Ordering::Acquire,
                |left| left.checked_sub(1),
            )
            .is_err()
    }
}

#[test]
fn cancelling_leaves_no_half_written_file() {
    let big = vec![7_u8; 3 * 1024 * 1024];
    let shelf = Shelf::new("take-cancel", &[("a.bin", &big), ("b.bin", &big)]);
    let zip = TakeTarget::Archive {
        path: shelf.out().join("a.zip").display().to_string(),
        naming: TakeNaming::Original,
        metadata: false,
    };
    for limit in 1..18 {
        for target in [shelf.folder(), zip.clone()] {
            let stop = StopAt(limit.into());
            let request = shelf.request(&["a.bin", "b.bin"], target);
            let result = shelf.run_with(request, &stop, None);
            for name in names(&shelf.out()) {
                let place = shelf.out().join(&name);
                if name.ends_with(".zip") {
                    assert!(result.is_ok(), "取消以后留着压缩包：{limit}");
                } else {
                    assert_eq!(fs::metadata(&place).unwrap().len(), big.len() as u64);
                }
                fs::remove_file(place).unwrap();
            }
            assert_eq!(shelf.staged(), 0);
        }
    }
}

#[test]
fn one_bad_file_does_not_stop_the_others() {
    let shelf = Shelf::new(
        "take-partial",
        &[
            ("a.txt", b"one"),
            ("b.png", b"not a picture"),
            ("c.txt", b""),
        ],
    );
    let mut request = shelf.request(&["没有.txt", "b.png", "a.txt"], shelf.folder());
    request.convert = Some(to("jpeg"));
    let done = shelf.run(request).unwrap();
    assert_eq!(names(&shelf.out()), ["a.txt"]);
    let failed = done.failed.iter().map(|failure| failure.path.as_str());
    assert_eq!(failed.collect::<Vec<_>>(), ["没有.txt", "b.png"]);
    assert!(done.files[0].note.as_deref().unwrap().contains("JPEG"));
    // 一个也没成时整件事算失败。
    assert!(shelf
        .run(shelf.request(&["没有.txt"], shelf.folder()))
        .is_err());
}

#[test]
fn places_outside_the_rules_are_refused() {
    let shelf = Shelf::new("take-bounds", &[("a.txt", b"one")]);
    fs::write(shelf.root.join("外面.txt"), "secret").unwrap();
    for path in ["../外面.txt", "a/../../外面.txt", ".momo/repository.json"] {
        assert!(
            shelf.run(shelf.request(&[path], shelf.folder())).is_err(),
            "{path}"
        );
    }
    let inside = shelf.library.join("导出").display().to_string();
    for path in [
        "交付",
        "",
        inside.as_str(),
        &format!("{}/../a", shelf.root.display()),
    ] {
        let target = TakeTarget::Folder {
            path: path.to_string(),
            naming: TakeNaming::Original,
            metadata: false,
        };
        assert!(
            shelf.run(shelf.request(&["a.txt"], target)).is_err(),
            "{path}"
        );
    }
    assert!(!shelf.library.join("导出").exists() && !shelf.out().exists());
}

#[cfg(unix)]
#[test]
fn links_that_lead_out_are_not_followed() {
    let shelf = Shelf::new("take-links", &[("f/a.txt", b"one")]);
    fs::write(shelf.root.join("外面.txt"), "secret").unwrap();
    std::os::unix::fs::symlink(shelf.root.join("外面.txt"), shelf.library.join("f/b.txt")).unwrap();
    std::os::unix::fs::symlink(&shelf.library, shelf.library.join("f/圈")).unwrap();
    std::os::unix::fs::symlink(shelf.library.join("f/a.txt"), shelf.library.join("f/c.txt"))
        .unwrap();
    let done = shelf.run(shelf.request(&["f"], shelf.folder())).unwrap();
    assert_eq!(names(&shelf.out().join("f")), ["a.txt", "c.txt"]);
    let failed = done.failed.iter().map(|failure| failure.path.as_str());
    assert_eq!(failed.collect::<Vec<_>>(), ["f/b.txt", "f/圈"]);
    assert!(shelf
        .run(shelf.request(&["f/b.txt"], shelf.folder()))
        .is_err());
}

#[test]
fn a_full_disk_is_said_before_anything_is_written() {
    let shelf = Shelf::new("take-full", &[("a.bin", &[0; 4096]), ("b.png", b"broken")]);
    let request = shelf.request(&["a.bin"], shelf.folder());
    let error = shelf
        .run_with(request, &NeverCancelled, Some(1000))
        .unwrap_err();
    assert!(
        error.contains("4.0 KB") && error.contains("1000 B"),
        "{error}"
    );
    assert!(names(&shelf.out()).is_empty());
    // 转格式转到一半写满：不当成这张图坏了。
    let mut request = shelf.request(&["b.png"], shelf.folder());
    request.convert = Some(to("jpeg"));
    let error = shelf
        .run_with(request, &NeverCancelled, Some(1000))
        .unwrap_err();
    assert_eq!(error, DISK_FULL);
}

#[test]
fn clear_pictures_become_white_not_black() {
    let image = RgbaImage::from_fn(40, 20, |x, _| match x < 20 {
        true => Rgba([0, 0, 0, 0]),
        false => Rgba([220, 30, 30, 255]),
    });
    let png = encoded(DynamicImage::ImageRgba8(image), image::ImageFormat::Png);
    let shelf = Shelf::new("take-clear", &[("标志.png", &png)]);
    let done = shelf.convert("标志.png", to("jpeg")).unwrap();
    assert!(done.files[0].converted && done.files[0].path.ends_with("标志.jpg"));
    let made = image::open(&done.files[0].path).unwrap();
    assert!(near(made.get_pixel(3, 10), [255; 3]) && near(made.get_pixel(35, 10), RED.0));
    // 缩小时透明像素里藏着的黑色不能渗进边缘。
    let small = TakeConvert {
        max_edge: Some(10),
        ..to("webp")
    };
    let done = shelf.convert("标志.png", small).unwrap();
    let made = image::open(&done.files[0].path).unwrap();
    assert_eq!(made.dimensions(), (10, 5));
    let edges = made.pixels().filter(|(.., pixel)| pixel[3] > 20);
    for (x, _, pixel) in edges {
        assert!(near(pixel, RED.0), "{x} {pixel:?}");
    }
}

/// 带方向 6（要顺时针转 90 度）的 JPEG。
fn sideways() -> Vec<u8> {
    let jpeg = encoded(halves(80, 40), image::ImageFormat::Jpeg);
    let mut exif =
        b"Exif\0\0II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0".to_vec();
    let mut bytes = jpeg[..2].to_vec();
    bytes.extend([0xFF, 0xE1]);
    bytes.extend((exif.len() as u16 + 2).to_be_bytes());
    bytes.append(&mut exif);
    bytes.extend(&jpeg[2..]);
    bytes
}

#[test]
fn photos_come_out_upright() {
    let jpeg = sideways();
    let shelf = Shelf::new("take-upright", &[("照片.jpg", &jpeg)]);
    for format in ["png", "webp", "bmp"] {
        let done = shelf.convert("照片.jpg", to(format)).unwrap();
        let made = image::open(&done.files[0].path).unwrap();
        assert_eq!(made.dimensions(), (40, 80), "{format}");
        assert!(near(made.get_pixel(20, 5), RED.0) && near(made.get_pixel(20, 75), BLUE.0));
    }
    // 已经是要的格式和大小，一个字节也不动。
    let same = TakeConvert {
        max_edge: Some(80),
        ..to("jpeg")
    };
    let done = shelf.convert("照片.jpg", same).unwrap();
    assert!(!done.files[0].converted);
    assert_eq!(fs::read(&done.files[0].path).unwrap(), jpeg);
    // 不说格式时照原来的，只改大小。
    let smaller = TakeConvert {
        format: None,
        max_edge: Some(40),
        ..to("")
    };
    let done = shelf.convert("照片.jpg", smaller).unwrap();
    assert!(done.files[0].path.ends_with(".jpg"));
    assert_eq!(
        image::image_dimensions(&done.files[0].path).unwrap(),
        (20, 40)
    );
}

#[test]
fn an_animation_gives_its_first_frame_and_says_so() {
    let mut gif = Vec::new();
    {
        let mut encoder = image::codecs::gif::GifEncoder::new(&mut gif);
        for color in [RED, BLUE] {
            let frame = DynamicImage::ImageRgb8(RgbImage::from_pixel(8, 8, color)).into_rgba8();
            encoder.encode_frame(image::Frame::new(frame)).unwrap();
        }
    }
    let shelf = Shelf::new("take-animation", &[("动.gif", &gif)]);
    let done = shelf.convert("动.gif", to("png")).unwrap();
    assert!(done.files[0].note.as_deref().unwrap().contains("第一帧"));
    assert!(near(
        image::open(&done.files[0].path).unwrap().get_pixel(4, 4),
        RED.0
    ));
}

/// 用广色域配置写的 PNG。
fn wide_gamut() -> (Vec<u8>, Vec<u8>) {
    let profile = moxcms::ColorProfile::new_display_p3().encode().unwrap();
    let mut bytes = Vec::new();
    let mut encoder = image::codecs::png::PngEncoder::new(&mut bytes);
    encoder.set_icc_profile(profile.clone()).unwrap();
    let image = RgbImage::from_pixel(8, 8, Rgb([200, 80, 40]));
    DynamicImage::ImageRgb8(image)
        .write_with_encoder(encoder)
        .unwrap();
    (bytes, profile)
}

#[test]
fn colours_keep_their_profile_or_are_converted() {
    let (png, profile) = wide_gamut();
    let shelf = Shelf::new("take-colour", &[("p3.png", &png)]);
    let read = |path: &str| image_codec_picture(Path::new(path));
    for format in ["jpeg", "webp"] {
        let done = shelf.convert("p3.png", to(format)).unwrap();
        let (_, kept) = read(&done.files[0].path);
        assert_eq!(kept.as_deref(), Some(&profile[..]), "{format}");
    }
    let done = shelf.convert("p3.png", to("bmp")).unwrap();
    let (made, _) = read(&done.files[0].path);
    let pixel = made.get_pixel(4, 4);
    assert!(pixel[0] > 205 && pixel[1] < 80, "换算到标准色彩：{pixel:?}");
}

fn image_codec_picture(path: &Path) -> (DynamicImage, Option<Vec<u8>>) {
    let picture = crate::services::image_codec::decode_original(path, 64, 1 << 30).unwrap();
    (picture.image, picture.icc_profile)
}

#[test]
fn pictures_too_large_for_a_format_say_so() {
    let png = encoded(DynamicImage::new_luma8(17_000, 1), image::ImageFormat::Png);
    let shelf = Shelf::new("take-large", &[("长.png", &png)]);
    let error = shelf.convert("长.png", to("webp")).unwrap_err();
    assert!(
        error.contains("16383") && error.contains("17000"),
        "{error}"
    );
    let smaller = TakeConvert {
        max_edge: Some(1000),
        ..to("webp")
    };
    let done = shelf.convert("长.png", smaller).unwrap();
    assert_eq!(
        image::image_dimensions(&done.files[0].path).unwrap(),
        (1000, 1)
    );
    assert!(shelf.convert("长.png", to("gif")).is_err());
}

#[test]
fn staging_hands_out_the_original_place_and_a_picture() {
    let png = encoded(halves(40, 20), image::ImageFormat::Png);
    let shelf = Shelf::new("take-staging", &[("a.png", &png), ("f/b.txt", b"b")]);
    let mut request = shelf.request(&["a.png"], TakeTarget::Staging);
    request.picture = true;
    let done = shelf.run(request).unwrap();
    assert_eq!(Path::new(&done.files[0].path), shelf.library.join("a.png"));
    let (picture, _) = image_codec_picture(Path::new(&done.picture.unwrap()));
    assert_eq!(picture.dimensions(), (40, 20));
    assert_eq!(shelf.staged(), 1);

    let done = shelf
        .run(shelf.request(&["f", "a.png"], TakeTarget::Staging))
        .unwrap();
    assert_eq!(Path::new(&done.files[0].path), shelf.library.join("f"));
    assert_eq!((done.files.len(), shelf.staged()), (2, 1), "没备东西的不留");

    let mut request = shelf.request(&["a.png", "f/b.txt"], TakeTarget::Staging);
    request.convert = Some(to("jpeg"));
    let done = shelf.run(request).unwrap();
    assert!(Path::new(&done.files[0].path).starts_with(shelf.state.root_path()));
    assert_eq!(
        Path::new(&done.files[1].path),
        shelf.library.join("f/b.txt")
    );
}

#[test]
fn staged_files_are_limited_and_cleared() {
    let root = super::super::test_support::unique_temp_dir("take-trim");
    let put = |bytes: usize| {
        let staging = Staging::create(&root, 100).unwrap();
        fs::write(staging.work_file().unwrap(), vec![0; bytes]).unwrap();
        staging
    };
    let first = put(30);
    first.keep();
    drop(first);
    assert!(put(101).check_size().is_err());
    std::thread::sleep(Duration::from_millis(20));
    let second = put(40);
    second.keep();
    let kept = second.path().to_path_buf();
    drop(second);
    // 下一次取用时超过一半，最早的先走。
    drop(put(1));
    assert_eq!(names(&root.join("take")).len(), 1);
    assert!(kept.is_dir());
    // 启动时只清放了一天的。
    clear_staging(&root);
    assert!(kept.is_dir());
    let old = SystemTime::now() - Duration::from_secs(2 * 24 * 60 * 60);
    #[cfg(unix)]
    {
        File::open(&kept).unwrap().set_modified(old).unwrap();
        clear_staging(&root);
        assert!(!kept.exists());
    }
    #[cfg(not(unix))]
    let _ = old;
    let _ = fs::remove_dir_all(root);
}
