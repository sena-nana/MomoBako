//! 名字的收拾：版本、架构和「安装包」不能混进标题。

use crate::naming::{architecture, platform, product, read_folder_name, read_name, version};

#[test]
fn file_names_are_split_into_title_and_version() {
    for (name, title, version) in [
        ("npp.8.6.9.Installer.x64", "npp", Some("8.6.9")),
        ("VSCodeSetup-x64-1.85.1", "VSCode", Some("1.85.1")),
        ("Firefox Setup 121.0", "Firefox", Some("121.0")),
        ("微信_v3.9.8_x64", "微信", Some("3.9.8")),
        ("foo_1.2.3-4_amd64", "foo", Some("1.2.3")),
        ("Foo-1.2.3-beta.1-arm64", "Foo", Some("1.2.3-beta.1")),
        ("BCompare4.4.7", "BCompare", Some("4.4.7")),
        ("7-Zip", "7-Zip", None),
        ("setup-foo", "foo", None),
        ("某某播放器安装包", "某某播放器", None),
        ("Some_Tool_Portable", "Some Tool", None),
        ("google-chrome", "google-chrome", None),
        ("Windows Terminal", "Windows Terminal", None),
        ("game v3", "game", Some("3")),
        ("1.2.3-foo", "foo", Some("1.2.3")),
        ("setup", "setup", None),
        ("2048", "2048", None),
        ("", "", None),
    ] {
        let named = read_name(name);
        assert_eq!(
            (named.title.as_str(), named.version.as_deref()),
            (title, version),
            "{name}"
        );
    }
}

#[test]
fn product_names_lose_versions_and_setup_words() {
    for (name, own, title) in [
        ("Notepad++ v8.6.9", Some("8.6.9"), "Notepad++"),
        (
            "Mozilla Firefox 115.0.2 (x64 zh-CN)",
            None,
            "Mozilla Firefox",
        ),
        ("Python 3.12.1 (64-bit)", None, "Python"),
        ("WiX Toolset v3.14.1.8722", None, "WiX Toolset"),
        ("Foo Setup", None, "Foo"),
        ("某某软件 安装程序", None, "某某软件"),
        ("Bar 8", Some("8.1.0"), "Bar"),
        ("Photoshop 2024", Some("25.0"), "Photoshop 2024"),
        ("7-Zip 24.09 (x64)", None, "7-Zip"),
        ("Windows Terminal", None, "Windows Terminal"),
        ("Setup", None, "Setup"),
        (
            "Microsoft Visual C++ 2015-2022 Redistributable (x64) - 14.38.33130",
            None,
            "Microsoft Visual C++ 2015-2022 Redistributable",
        ),
    ] {
        assert_eq!(product(name, own), title, "{name}");
    }
}

#[test]
fn versions_are_written_one_way() {
    for (text, plain) in [
        ("1, 2, 3, 0", Some("1.2.3")),
        ("1.2.3.0+abc (x64)", Some("1.2.3")),
        ("v2.0-beta2", Some("2.0-beta2")),
        ("0.0.0.0", None),
        ("dev", None),
        ("12", Some("12")),
    ] {
        assert_eq!(version(text).as_deref(), plain, "{text}");
    }
}

#[test]
fn folder_names_drop_their_tags() {
    let named = read_folder_name("[RJ123456][汉化] 某某物语 Ver1.03 [PC]");
    assert_eq!(
        (named.title.as_str(), named.version.as_deref()),
        ("某某物语", Some("1.03"))
    );
    assert_eq!(
        read_folder_name("(18.05.2020) 名字 v1.2.0 官中").title,
        "名字"
    );
    assert_eq!(read_folder_name("[社团] 名字").title, "[社团] 名字");
}

#[test]
fn platforms_and_architectures_come_from_whole_words() {
    assert_eq!(platform("foo-win64"), Some("Windows"));
    assert_eq!(platform("foo-darwin-arm64"), Some("macOS"));
    assert_eq!(platform("Twin Peaks"), None);
    assert_eq!(platform("machine"), None);
    assert_eq!(architecture("foo_x86_64"), Some("64 位"));
    assert_eq!(architecture("foo-x86"), Some("32 位"));
    assert_eq!(architecture("Nintendo64 pack"), None);
    assert_eq!(architecture("foo-aarch64"), Some("ARM64"));
}
