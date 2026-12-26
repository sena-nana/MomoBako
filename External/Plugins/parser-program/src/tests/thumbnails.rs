//! 缩略图：图标的底色、封面和没有可画的。

use image::RgbaImage;
use serde_json::{json, Value};

use super::build::{png, program, Program};
use super::Library;

fn draw(
    library: &Library,
    file: &str,
    folder: Option<&str>,
    edge: u32,
) -> (Value, Option<RgbaImage>) {
    let output = library.0.join("out.png");
    let _ = std::fs::remove_file(&output);
    let asked = json!({ "outputPath": output, "maxEdge": edge });
    let answer = library
        .call("work.thumbnail", file, folder, asked)
        .expect("answered");
    (
        answer,
        image::open(&output).ok().map(|image| image.into_rgba8()),
    )
}

/// 图标居中占一半，底是同一个色调的浅色。
#[test]
fn an_icon_sits_on_a_pale_ground_of_its_own_color() {
    let library = Library::new("tile");
    library.put("a.exe", program("Foo", "V", "1.0"));
    let (answer, image) = draw(&library, "a.exe", None, 200);
    let image = image.expect("drawn");
    assert_eq!(answer, json!({ "width": 200, "height": 200 }));
    assert_eq!(image.get_pixel(100, 100).0, [200, 30, 30, 255]);
    let [red, green, blue, alpha] = image.get_pixel(5, 5).0;
    assert!(
        red > green && green == blue && green > 200 && alpha == 255,
        "{red} {green} {blue}"
    );
    let ground = *image.get_pixel(5, 5);
    let wide = (0..200)
        .filter(|x| *image.get_pixel(*x, 100) != ground)
        .count();
    assert!((98..=102).contains(&wide), "{wide}");
}

#[test]
fn a_game_prefers_its_cover() {
    let library = Library::new("cover");
    library.put("g/Star.exe", program("", "", ""));
    library.touch(&["g/Star_Data/globalgamemanagers"]);
    let (_, image) = draw(&library, "g/Star.exe", Some("g"), 100);
    assert_eq!(image.expect("icon").get_pixel(50, 50).0, [200, 30, 30, 255]);
    let mut cover = std::io::Cursor::new(Vec::new());
    let picture = RgbaImage::from_pixel(300, 450, image::Rgba([0, 90, 0, 255]));
    picture
        .write_to(&mut cover, image::ImageFormat::Png)
        .expect("png");
    library.put("g/cover.png", cover.into_inner());
    let (answer, image) = draw(&library, "g/Star.exe", Some("g"), 150);
    assert_eq!(answer, json!({ "width": 100, "height": 150 }));
    assert_eq!(image.expect("cover").get_pixel(5, 5).0, [0, 90, 0, 255]);
}

#[test]
fn nothing_worth_drawing_is_said_so() {
    let library = Library::new("none");
    library.put("p/Cargo.toml", "[package]\nname='x'\n");
    library.put("p/cover.png", png(8, [1, 1, 1, 255]));
    library.put(
        "a.exe",
        Program {
            texts: vec![("ProductName", "X")],
            ..Program::default()
        }
        .build(),
    );
    library.touch(&["a.dmg"]);
    let none = json!({ "none": true });
    assert_eq!(
        draw(&library, "p/Cargo.toml", Some("p"), 100),
        (none.clone(), None)
    );
    assert_eq!(draw(&library, "a.exe", None, 100), (none.clone(), None));
    assert_eq!(draw(&library, "a.dmg", None, 100), (none, None));
}
