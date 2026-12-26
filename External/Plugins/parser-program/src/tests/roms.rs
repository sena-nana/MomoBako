//! 游戏机的文件。

use serde_json::{json, Value};

use super::build::{png, wide};
use super::Library;

fn put(bytes: &mut [u8], at: usize, value: &[u8]) {
    bytes[at..at + value.len()].copy_from_slice(value);
}

fn nds() -> Vec<u8> {
    let mut rom = vec![0; 0x1000];
    put(&mut rom, 0, b"SAMPLE");
    put(&mut rom, 0x0C, b"ABCJ01");
    put(&mut rom, 0x68, &0x400u32.to_le_bytes());
    // 图标全用一号颜色：红。
    rom[0x420..0x620].fill(0x11);
    put(&mut rom, 0x622, &31u16.to_le_bytes());
    put(&mut rom, 0x640, &wide("示例のゲーム\n副題\n会社"));
    put(&mut rom, 0x740, &wide("Sample Game\nMaker"));
    rom
}

fn smdh() -> Vec<u8> {
    let mut smdh = vec![0; 0x36C0];
    put(&mut smdh, 0, b"SMDH");
    put(&mut smdh, 8 + 0x200, &wide("Short"));
    put(&mut smdh, 8 + 0x280, &wide("Long Name"));
    put(&mut smdh, 8 + 0x380, &wide("Publisher"));
    put(&mut smdh, 0x2018, &2u32.to_le_bytes());
    // RGB565 的绿。
    for point in smdh[0x24C0..].chunks_exact_mut(2) {
        point.copy_from_slice(&0x07E0u16.to_le_bytes());
    }
    smdh
}

fn card(smdh: &[u8]) -> Vec<u8> {
    let mut rom = vec![0; 0x4600 + smdh.len()];
    put(&mut rom, 0x100, b"NCSD");
    put(&mut rom, 0x120, &0x20u32.to_le_bytes());
    put(&mut rom, 0x4100, b"NCCH");
    put(&mut rom, 0x41A0, &1u32.to_le_bytes());
    put(&mut rom, 0x4200, b"icon\0\0\0\0");
    put(&mut rom, 0x4400, smdh);
    rom
}

/// 一张光盘：根目录里一个文件夹，文件夹里两个文件。
fn disc(folder: &str, files: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut disc = vec![0; 20 * 2048];
    let row = |name: &str, sector: u32, size: u32| {
        let mut row = vec![0u8; 33];
        row[2..6].copy_from_slice(&sector.to_le_bytes());
        row[10..14].copy_from_slice(&size.to_le_bytes());
        row[32] = name.len() as u8;
        row.extend(name.bytes());
        row.resize(row.len().next_multiple_of(2), 0);
        row[0] = row.len() as u8;
        row
    };
    put(&mut disc, 16 * 2048, b"\x01CD001");
    put(&mut disc, 16 * 2048 + 156, &row("\0", 18, 2048));
    let inside = if folder.is_empty() { 18 } else { 19 };
    if !folder.is_empty() {
        put(&mut disc, 18 * 2048, &row(folder, 19, 2048));
    }
    let mut at = inside * 2048;
    for (name, content) in files {
        let sector = (disc.len() / 2048) as u32;
        let entry = row(&format!("{name};1"), sector, content.len() as u32);
        put(&mut disc, at, &entry);
        at += entry.len();
        disc.extend(content);
        disc.resize(disc.len().next_multiple_of(2048), 0);
    }
    disc
}

fn parameters(pairs: &[(&str, &str)]) -> Vec<u8> {
    let (mut keys, mut values, mut rows) = (Vec::new(), Vec::new(), Vec::new());
    for (key, value) in pairs {
        rows.extend((keys.len() as u16).to_le_bytes());
        rows.extend([4, 2]);
        for number in [value.len() + 1, value.len() + 1, values.len()] {
            rows.extend((number as u32).to_le_bytes());
        }
        keys.extend(key.bytes().chain([0]));
        values.extend(value.bytes().chain([0]));
    }
    let first = 20 + rows.len();
    let mut bytes = b"\0PSF\x01\x01\0\0".to_vec();
    for number in [first, first + keys.len(), pairs.len()] {
        bytes.extend((number as u32).to_le_bytes());
    }
    [bytes, rows, keys, values].concat()
}

/// 压成 CSO：奇数块压缩，偶数块照原样放。
fn packed(disc: &[u8]) -> Vec<u8> {
    let mut bytes = b"CISO".to_vec();
    bytes.extend(24u32.to_le_bytes());
    bytes.extend((disc.len() as u64).to_le_bytes());
    bytes.extend(2048u32.to_le_bytes());
    bytes.extend([1, 0, 0, 0]);
    let blocks: Vec<_> = disc.chunks(2048).collect();
    let mut data = Vec::new();
    let start = 24 + (blocks.len() + 1) * 4;
    for (index, block) in blocks.iter().enumerate() {
        let plain = index % 2 == 0;
        let at = (start + data.len()) as u32 | if plain { 0x8000_0000 } else { 0 };
        bytes.extend(at.to_le_bytes());
        if plain {
            data.extend(*block);
        } else {
            let mut deflate = flate2::write::DeflateEncoder::new(Vec::new(), Default::default());
            std::io::Write::write_all(&mut deflate, block).expect("deflate");
            data.extend(deflate.finish().expect("deflate"));
        }
    }
    bytes.extend(((start + data.len()) as u32).to_le_bytes());
    bytes.extend(data);
    bytes
}

#[test]
fn handheld_headers_give_title_region_and_icon() {
    let library = Library::new("handheld");
    library.put("0001.nds", nds());
    assert_eq!(
        library.fields("0001.nds"),
        json!({ "title": "示例のゲーム 副題", "developer": "会社", "platform": "NDS", "region": "日本", "libraryKind": "game" })
    );
    library.put("a.3ds", card(&smdh()));
    assert_eq!(
        library.fields("a.3ds"),
        json!({ "title": "Long Name", "developer": "Publisher", "platform": "3DS", "region": "美国", "libraryKind": "game" })
    );
    let output = library.0.join("out.png");
    for (name, color) in [("0001.nds", [255, 0, 0, 255]), ("a.3ds", [0, 255, 0, 255])] {
        let answer = library.call(
            "work.thumbnail",
            name,
            None,
            json!({ "outputPath": output, "maxEdge": 200 }),
        );
        assert_eq!(answer, Ok(json!({ "width": 200, "height": 200 })));
        let image = image::open(&output).expect("png").into_rgba8();
        assert_eq!(image.get_pixel(100, 100).0, color, "{name}");
    }
}

/// 卡带里的标题是截短的大写，文件名说的是同一个名字时用文件名；对不上的照卡带写。
#[test]
fn cartridge_titles_defer_to_a_fuller_file_name() {
    let library = Library::new("cartridge");
    let mut gba = vec![0; 0x200];
    put(&mut gba, 0xA0, b"SAMPLE EMER\0BPEE01");
    gba[0xB2] = 0x96;
    library.put("Sample - Emerald Version (USA, Europe).gba", &gba);
    library.put("1234.gba", &gba);
    let title = |name: &str| library.fields(name)["title"].clone();
    assert_eq!(
        title("Sample - Emerald Version (USA, Europe).gba"),
        "Sample - Emerald Version"
    );
    assert_eq!(title("1234.gba"), "SAMPLE EMER");
    assert_eq!(library.fields("1234.gba")["region"], "美国");
    let mut gb = vec![0; 0x200];
    put(&mut gb, 0x104, &[0xCE, 0xED, 0x66, 0x66]);
    put(&mut gb, 0x134, b"TETRA");
    gb[0x143] = 0x80;
    library.put("x.gb", &gb);
    assert_eq!(
        library.fields("x.gb"),
        json!({ "title": "TETRA", "platform": "Game Boy Color", "region": "日本", "libraryKind": "game" })
    );
    let mut n64 = vec![0; 0x1000];
    put(&mut n64, 0, &0x8037_1240u32.to_be_bytes());
    put(&mut n64, 0x20, b"RACER 64            ");
    n64[0x3E] = b'J';
    let mut swapped = n64.clone();
    swapped.chunks_exact_mut(2).for_each(|pair| pair.reverse());
    for (name, rom) in [("a.z64", &n64), ("b.v64", &swapped)] {
        library.put(name, rom);
        assert_eq!(library.fields(name)["title"], "RACER 64", "{name}");
        assert_eq!(library.fields(name)["region"], "日本");
    }
    let mut sfc = vec![0; 0x8000 + 512];
    put(&mut sfc, 512 + 0x7FC0, b"SAMPLE QUEST         ");
    put(&mut sfc, 512 + 0x7FDC, &[0x34, 0x12, 0xCB, 0xED]);
    library.put("c.smc", &sfc);
    assert_eq!(
        library.fields("c.smc"),
        json!({ "title": "SAMPLE QUEST", "platform": "SFC", "region": "日本", "libraryKind": "game" })
    );
}

#[test]
fn discs_are_told_from_ordinary_images() {
    let library = Library::new("discs");
    let table = parameters(&[
        ("DISC_ID", "ULJM00001"),
        ("DISC_VERSION", "1.02"),
        ("TITLE", "某某战记"),
    ]);
    let files = [
        ("PARAM.SFO", table),
        ("ICON0.PNG", png(40, [0, 0, 255, 255])),
    ];
    let psp = disc("PSP_GAME", &files);
    let fields = json!({ "title": "某某战记", "version": "1.02", "platform": "PSP", "region": "日本", "libraryKind": "game" });
    library.put("a.iso", &psp);
    library.put("b.cso", packed(&psp));
    let output = json!({ "outputPath": library.0.join("out.png"), "maxEdge": 100 });
    for name in ["a.iso", "b.cso"] {
        assert_eq!(library.fields(name), fields, "{name}");
        let drawn = library.call("work.thumbnail", name, None, output.clone());
        assert_eq!(drawn, Ok(json!({ "width": 100, "height": 100 })), "{name}");
    }
    let start = b"BOOT2 = cdrom0:\\SLPM_123.45;1\r\nVER = 1.00\r\n".to_vec();
    library.put("老游戏 (Japan).iso", disc("", &[("SYSTEM.CNF", start)]));
    assert_eq!(
        library.fields("老游戏 (Japan).iso"),
        json!({ "title": "老游戏", "platform": "PS2", "region": "日本", "libraryKind": "game" })
    );
    // 普通的镜像还是压缩包，什么也不写。
    library.put("data.iso", disc("", &[("README.TXT", b"hi".to_vec())]));
    assert_eq!(library.fields("data.iso"), Value::Null);
    let mut wii = vec![0; 0x400];
    put(&mut wii, 0, b"RABE01");
    put(&mut wii, 0x18, &0x5D1C_9EA3u32.to_be_bytes());
    put(&mut wii, 0x20, b"Sample Resort");
    library.put("w.iso", &wii);
    assert_eq!(
        library.fields("w.iso"),
        json!({ "title": "Sample Resort", "platform": "Wii", "region": "美国", "libraryKind": "game" })
    );
}

/// 加了密的只看文件名。
#[test]
fn encrypted_files_go_by_their_names() {
    let library = Library::new("encrypted");
    library.touch(&[
        "某某传说 [0100ABCD12345678][v196608][日本].nsp",
        "Thing (Europe) (Rev 1).chd",
    ]);
    library.put("Secret (Japan).3ds", card(&[7; 0x36C0]));
    assert_eq!(
        library.fields("某某传说 [0100ABCD12345678][v196608][日本].nsp"),
        json!({ "title": "某某传说", "version": "196608", "platform": "Switch", "region": "日本", "libraryKind": "game" })
    );
    assert_eq!(
        library.fields("Thing (Europe) (Rev 1).chd"),
        json!({ "title": "Thing", "version": "1", "region": "欧洲", "libraryKind": "game" })
    );
    assert_eq!(library.fields("Secret (Japan).3ds")["title"], "Secret");
}
