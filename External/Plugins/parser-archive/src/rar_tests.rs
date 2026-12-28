//! RAR 的链接和坏文件。没有能造 RAR 的库，这里自己写最简单的那种：RAR 5，不压缩。

use super::*;

/// 里面的一个条目。
#[derive(Default)]
struct Item<'a> {
    name: &'a str,
    body: &'a [u8],
    /// 哪种链接，指向哪。
    link: Option<(u64, &'a str)>,
    broken: bool,
}

/// 每字节 7 位的整数。
fn number(mut value: u64) -> Vec<u8> {
    let mut bytes = Vec::new();
    while value >= 0x80 {
        bytes.push(value as u8 | 0x80);
        value >>= 7;
    }
    bytes.push(value as u8);
    bytes
}

fn sum(bytes: &[u8]) -> [u8; 4] {
    let mut crc = flate2::Crc::new();
    crc.update(bytes);
    crc.sum().to_le_bytes()
}

/// 一段头：校验、长度、内容。
fn block(content: &[u8]) -> Vec<u8> {
    let sized = [number(content.len() as u64), content.to_vec()].concat();
    [&sum(&sized)[..], &sized].concat()
}

fn rar_of(items: &[Item]) -> Vec<u8> {
    let mut bytes = b"Rar!\x1A\x07\x01\x00".to_vec();
    bytes.extend(block(&[1, 0, 0]));
    for item in items {
        let extra = item.link.map_or(Vec::new(), |(kind, target)| {
            let length = number(target.len() as u64);
            let record = [&[5][..], &number(kind), &[0], &length, target.as_bytes()].concat();
            [number(record.len() as u64), record].concat()
        });
        let mut check = sum(item.body);
        check[0] ^= u8::from(item.broken);
        // 类型 2，后面带附加段和数据段；文件标志 4 是有校验；系统 1 是 Unix。
        let head = [
            &[2, 3][..],
            &number(extra.len() as u64),
            &number(item.body.len() as u64),
            &[4],
            &number(item.body.len() as u64),
            &number(if item.link.is_some() {
                0o120_777
            } else {
                0o100_644
            }),
            &check,
            &[0, 1],
            &number(item.name.len() as u64),
            item.name.as_bytes(),
            &extra,
        ];
        bytes.extend(block(&head.concat()));
        bytes.extend(item.body);
    }
    bytes.extend(block(&[5, 0, 0]));
    bytes
}

fn listed(path: &Path) -> Vec<Value> {
    let listed = ask("archive.list", json!({ "absolutePath": path })).expect("list");
    listed["entries"].as_array().expect("entries").clone()
}

/// 符号链接不列也不建，指到外面的也一样；相同的文件取到一样的内容。
#[test]
fn links_in_a_rar_never_leave_the_folder() {
    let workspace = Workspace::new("rar-links");
    let secret = workspace.0.join("secret.txt");
    std::fs::write(&secret, b"outside").expect("secret");
    let path = workspace.0.join("a.rar");
    let item = |name, body, link| Item {
        name,
        body,
        link,
        broken: false,
    };
    let out = "../../../../../../../../secret.txt";
    let bytes = rar_of(&[
        item("a.txt", b"same", None),
        item("a/b/c/d/e/f/g/h/link.txt", b"", Some((1, out))),
        item("copy.txt", b"", Some((5, "a.txt"))),
        item("hard.txt", b"", Some((4, "a.txt"))),
        item("nowhere.txt", b"", Some((5, "gone.txt"))),
        item("z.txt", b"last", None),
    ]);
    std::fs::write(&path, bytes).expect("rar");
    let entries = listed(&path);
    let names = entries.iter().map(|entry| &entry["path"]);
    let expected = ["a.txt", "copy.txt", "hard.txt", "z.txt"];
    assert_eq!(names.collect::<Vec<_>>(), expected);
    let same = |name: &str| (name.to_string(), b"same".to_vec());
    let last = ("z.txt".to_string(), b"last".to_vec());
    assert_eq!(
        contents(&path, None),
        [same("a.txt"), same("copy.txt"), same("hard.txt"), last]
    );
    // 只要引用，不要原来那个；直接点名要链接的也没有。
    let (copy, link) = (workspace.0.join("copy"), workspace.0.join("link"));
    let asked = json!({
        "absolutePath": path, "maxBytes": 1000,
        "outputs": [{ "index": 2, "outputPath": copy }, { "index": 1, "outputPath": link }],
    });
    let taken = ask("archive.extract", asked).expect("extract");
    let error = |index: usize| {
        let files = taken["files"].as_array().expect("files").iter();
        let mut file = files.filter(|file| file["index"] == json!(index));
        file.next().expect("file")["error"].clone()
    };
    assert!(error(2).is_null() && error(1).is_string(), "{taken}");
    assert_eq!(std::fs::read(&copy).expect("copy"), b"same");
    assert!(std::fs::symlink_metadata(&link).is_err());
}

/// 中间坏了一个，前后的照样取得出来。
#[test]
fn one_broken_file_does_not_stop_a_rar() {
    let workspace = Workspace::new("rar-broken");
    let path = workspace.0.join("a.rar");
    let names = ["1.txt", "2.txt", "3.txt", "4.txt"];
    let items = names.map(|name| Item {
        name,
        body: b"text",
        broken: name.starts_with(['2', '3']),
        ..Default::default()
    });
    std::fs::write(&path, rar_of(&items)).expect("rar");
    let outputs = listed(&path);
    let outputs = outputs.iter().map(|entry| {
        let output = workspace.0.join(entry["index"].to_string());
        json!({ "index": entry["index"], "outputPath": output })
    });
    let outputs = outputs.collect::<Vec<_>>();
    let asked = json!({ "absolutePath": path, "outputs": outputs, "maxBytes": 1000 });
    let taken = ask("archive.extract", asked).expect("extract");
    let states = taken["files"].as_array().expect("files").iter();
    let fine = states.map(|file| file["error"].is_null());
    assert_eq!(fine.collect::<Vec<_>>(), [true, false, false, true]);
    assert_eq!(std::fs::read(workspace.0.join("3")).expect("last"), b"text");
}
