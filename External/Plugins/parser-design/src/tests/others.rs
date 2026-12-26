//! Clip Studio、Affinity、InDesign、After Effects 和 Premiere：照知道的那点结构凑的文件。

use std::io::Write;

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use rusqlite::Connection;
use serde_json::json;

use super::{draw, jpeg, layer, near, open, png, Folder};

fn chunk(name: &[u8; 4], bytes: &[u8]) -> Vec<u8> {
    let mut out = b"CHNK".to_vec();
    out.extend(name);
    out.extend((bytes.len() as u64).to_be_bytes());
    out.extend(bytes);
    out
}

#[test]
fn clip_studio_reads_its_database() {
    let folder = Folder::new("clip");
    let mut database = Connection::open_in_memory().expect("database");
    database
        .execute_batch(
            "CREATE TABLE Canvas(CanvasWidth REAL, CanvasHeight REAL, CanvasResolution REAL,
                                 CanvasUnit INTEGER, CanvasRootFolder INTEGER);
             INSERT INTO Canvas VALUES(210, 297, 254, 2, 1);
             CREATE TABLE CanvasPreview(ImageWidth INTEGER, ImageData BLOB);
             CREATE TABLE Layer(MainId INTEGER, LayerName TEXT, LayerFolder INTEGER, LayerVisibility INTEGER,
                                LayerOpacity INTEGER, LayerComposite INTEGER, LayerFirstChildIndex INTEGER,
                                LayerNextIndex INTEGER, LayerType INTEGER);
             INSERT INTO Layer VALUES(1, '', 1, 1, 256, 0, 2, 0, 256), (2, '用纸', 0, 1, 256, 0, 0, 3, 1584),
                                     (3, '线稿', 0, 0, 128, 0, 0, 0, 1);",
        )
        .expect("tables");
    let picture = png(4, 6, |_, _| [30, 60, 90, 255]);
    let insert = "INSERT INTO CanvasPreview VALUES(4, ?1)";
    database.execute(insert, [&picture]).expect("preview");
    let content = database.serialize("main").expect("serialized");
    let mut bytes = b"CSFCHUNK\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\x18".to_vec();
    bytes.extend(chunk(b"Head", &[0; 40]));
    bytes.extend(chunk(b"SQLi", &content));
    let path = folder.put("a.clip", bytes);
    let document = open(&path).expect("opened");
    // 210 × 297 毫米，每英寸 254 点。
    assert_eq!(
        (&document["width"], &document["height"]),
        (&json!(2100), &json!(2970))
    );
    assert_eq!(document["picture"], "preview");
    assert_eq!(document["layers"][0]["name"], "线稿");
    let sketch = layer(&document, "线稿");
    assert_eq!(
        (&sketch["visible"], &sketch["opacity"]),
        (&json!(false), &json!(50))
    );
    assert_eq!(sketch["drawable"], false);
    let (drawn, _) = draw(&path, json!({})).expect("drawn");
    near(&drawn, (1, 1), [30, 60, 90, 255]);
}

#[test]
fn affinity_shows_its_largest_picture() {
    let folder = Folder::new("affinity");
    let mut bytes = vec![0x00, 0xff, 0x4b, 0x41, 0, 0, 0, 0];
    bytes.extend(png(4, 4, |_, _| [1, 1, 1, 255]));
    bytes.extend([7; 100]);
    bytes.extend(png(20, 10, |x, y| [x as u8 * 9, y as u8 * 20, 200, 255]));
    let path = folder.put("a.afdesign", &bytes);
    let document = open(&path).expect("opened");
    assert_eq!(
        (&document["width"], &document["tool"]),
        (&json!(20), &json!("Affinity Designer"))
    );
    let (drawn, _) = draw(&path, json!({})).expect("drawn");
    near(&drawn, (10, 5), [90, 100, 200, 255]);
    let path = folder.put("b.afphoto", &bytes[..8]);
    assert_eq!(open(&path).expect("opened")["picture"], "none");
}

#[test]
fn indesign_lays_out_its_page_thumbnails() {
    let folder = Folder::new("indesign");
    let page = |color: [u8; 3]| {
        let picture = STANDARD.encode(jpeg(30, 40, color));
        format!("<rdf:li><xmpGImg:image>{picture}</xmpGImg:image></rdf:li>")
    };
    let packet = format!(
        r#"<x:xmpmeta xmlns:x="x"><rdf:RDF xmlns:rdf="r" xmlns:xmpGImg="g" xmlns:stFnt="f" xmlns:stRef="s">
        <a>{}{}</a><stFnt:fontName>FZShuSong-Z01</stFnt:fontName><stRef:filePath>图/封面.psd</stRef:filePath>
        </rdf:RDF></x:xmpmeta>"#,
        page([200, 0, 0]),
        page([0, 0, 200])
    );
    let mut bytes = vec![0x06, 0x06, 0xed, 0xf5, 0xd8, 0x1d, 0x46, 0xe5];
    bytes.extend([0; 5000]);
    bytes.extend(packet.as_bytes());
    let path = folder.put("a.indd", bytes);
    folder.put("图/封面.psd", "");
    let document = open(&path).expect("opened");
    assert_eq!(document["boards"].as_array().expect("boards").len(), 2);
    assert_eq!(document["picture"], "preview");
    assert_eq!(document["links"][0]["name"], "封面.psd");
    assert!(document["links"][0]["path"].is_string());
    assert_eq!(document["fonts"][0]["name"], "FZShuSong-Z01");
    let (second, _) = draw(&path, json!({ "board": 1 })).expect("page");
    let blue = second.get_pixel(15, 20).0;
    assert!(blue[2] > 180 && blue[0] < 20, "{blue:?}");
    let (whole, _) = draw(&path, json!({})).expect("whole");
    assert_eq!(whole.dimensions(), (76, 40));
}

#[test]
fn projects_only_list_their_footage() {
    let folder = Folder::new("projects");
    folder.put("素材/开场.mp4", "");
    let project = r#"<?xml version="1.0"?><PremiereData Version="3">
        <Media><FilePath>D:\片子\素材\开场.mp4</FilePath><ActualMediaFilePath>D:\片子\A &amp; B.mov</ActualMediaFilePath></Media>
        <Media><FilePath>D:\片子\素材\开场.mp4</FilePath></Media></PremiereData>"#;
    let mut packed = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    packed.write_all(project.as_bytes()).expect("gzip");
    let packed = packed.finish().expect("gzip");
    for bytes in [project.as_bytes(), &packed] {
        let path = folder.put("a.prproj", bytes);
        let document = open(&path).expect("opened");
        assert_eq!(document["picture"], "none");
        assert!(document["reason"].is_string());
        let links = document["links"].as_array().expect("links");
        assert_eq!(links.len(), 2);
        assert!(links[0]["path"]
            .as_str()
            .expect("path")
            .ends_with("开场.mp4"));
        assert_eq!(
            (&links[1]["name"], &links[1]["missing"]),
            (&json!("A & B.mov"), &json!(true))
        );
        assert!(draw(&path, json!({})).is_err());
    }
    let mut bytes = b"RIFX\0\0\x01\0Egg!".to_vec();
    bytes.extend(br#"xx{"fullpath":"D:\\a\\\u6d77.png","platform":"Win"}yy"#);
    let path = folder.put("a.aep", bytes);
    let document = open(&path).expect("opened");
    assert_eq!(
        document["links"],
        json!([{ "name": "海.png", "missing": true }])
    );
    assert_eq!(document["picture"], "none");
}
