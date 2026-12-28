//! 单个安装包和程序。

use serde_json::{json, Value};

use super::build::{self, png, program, Program};
use super::Library;

/// 同一款软件的几个版本、几种装法，标题和厂商都要一样，不然归不到一组。
#[test]
fn versions_of_one_program_share_title_and_vendor() {
    let library = Library::new("versions");
    let vendor = "某某公司 mail@example.com";
    library.put(
        "Foo-1.0-x64-Setup.exe",
        program("Foo 1.0", vendor, "1.0.0.0"),
    );
    library.put(
        "Foo_2.1.3_portable.exe",
        program("Foo v2.1.3 (64-bit)", vendor, "2.1.3"),
    );
    library.put("foo3.exe", program("Foo Installer", vendor, "3, 0, 1, 0"));
    let properties = [
        ("ProductName", "Foo 4.0 (x64)"),
        ("Manufacturer", "某某公司"),
        ("ProductVersion", "4.0.12"),
    ];
    library.put("foo.msi", build::msi(&properties, "x64", vec![]));
    let all = library.sync();
    let names: Vec<_> = all
        .as_object()
        .expect("fields")
        .values()
        .map(|fields| (&fields["title"], &fields["vendor"]))
        .collect();
    assert_eq!(names, vec![(&json!("Foo"), &json!("某某公司")); 4]);
    let versions = [
        "Foo-1.0-x64-Setup.exe",
        "Foo_2.1.3_portable.exe",
        "foo3.exe",
        "foo.msi",
    ];
    let versions = versions.map(|name| all[name]["version"].clone());
    assert_eq!(
        versions,
        ["1.0.0", "2.1.3", "3.0.1", "4.0.12"].map(Value::from)
    );
    assert_eq!(all["Foo_2.1.3_portable.exe"]["installerType"], "便携版");
}

#[test]
fn a_program_tells_its_system_and_signer() {
    let library = Library::new("exe");
    let own = Program {
        texts: vec![
            ("ProductName", "画板"),
            ("CompanyName", "作者"),
            ("ProductVersion", "1.2"),
        ],
        signature: build::signature("Example Ltd."),
        ..Program::default()
    };
    library.put("a.exe", own.build());
    assert_eq!(
        library.fields("a.exe"),
        json!({
            "title": "画板", "vendor": "作者", "version": "1.2", "platform": "Windows",
            "architecture": "64 位", "requirement": "Windows 7 或更高", "releaseDate": "2023-04-05",
        })
    );
    let opened = library.open("a.exe", None);
    assert_eq!(opened["signer"], "Example Ltd.");
    assert_eq!(library.inners(&opened["launch"]), ["a.exe"]);
    assert_eq!(opened["pictures"], json!([]));
    // 没有签名时用编译的日子。
    library.put("b.exe", program("画板", "作者", "1.2"));
    assert_eq!(library.fields("b.exe")["releaseDate"], "2024-01-02");
}

/// 安装程序的壳是打包工具编的，架构、最低系统和日期不能当成软件的。
#[test]
fn installers_are_told_by_their_marks() {
    let library = Library::new("installers");
    let texts = || vec![("ProductName", "Foo"), ("ProductVersion", "1.2")];
    let overlay = |bytes: &[u8]| Program {
        texts: texts(),
        overlay: bytes.to_vec(),
        ..Program::default()
    };
    let mut inno = texts();
    inno.push(("Comments", "This installation was built with Inno Setup."));
    let section = |name| Program {
        texts: texts(),
        section: Some(name),
        ..Program::default()
    };
    let samples = [
        (
            overlay(b"\0\0\0\0\xEF\xBE\xAD\xDENullsoftInst"),
            "NSIS 安装包",
        ),
        (
            Program {
                texts: inno,
                ..Program::default()
            },
            "Inno Setup 安装包",
        ),
        (section(".wixburn"), "WiX 安装包"),
        (overlay(b"xxInstallShield"), "InstallShield 安装包"),
        (overlay(b"7z\xBC\xAF\x27\x1Cxx"), "7-Zip 自解压包"),
        (overlay(b"Rar!\x1A\x07\x01\0"), "WinRAR 自解压包"),
    ];
    for (index, (sample, kind)) in samples.into_iter().enumerate() {
        let name = format!("{index}.exe");
        library.put(&name, sample.build());
        assert_eq!(
            library.fields(&name),
            json!({ "title": "Foo", "version": "1.2", "platform": "Windows", "installerType": kind }),
        );
    }
}

/// 程序里把 8.6.9 写成 8.69 的，信文件名。打包工具的名字不是软件的名字。
#[test]
fn the_file_name_fills_what_the_program_leaves_out() {
    let library = Library::new("fallback");
    library.put("npp.8.6.9.exe", program("Notepad++", "", "8.69"));
    assert_eq!(library.fields("npp.8.6.9.exe")["version"], "8.6.9");
    library.put("Bar-3.1-x64.exe", program("7-Zip SFX", "", ""));
    let fields = library.fields("Bar-3.1-x64.exe");
    assert_eq!(
        (&fields["title"], &fields["version"]),
        (&json!("Bar"), &json!("3.1"))
    );
    library.touch(&["软件/某某输入法_v5.2_arm64.dmg"]);
    assert_eq!(
        library.fields("软件/某某输入法_v5.2_arm64.dmg"),
        json!({ "title": "某某输入法", "version": "5.2", "platform": "macOS", "architecture": "ARM64" })
    );
}

#[test]
fn an_msi_is_read_from_its_tables() {
    let library = Library::new("msi");
    let properties = [
        ("ProductName", "某某软件 2.0"),
        ("Manufacturer", "公司"),
        ("ProductVersion", "2.0.1"),
        ("ARPPRODUCTICON", "app.ico"),
        ("ARPURLINFOABOUT", "https://example.com"),
    ];
    library.put(
        "a.msi",
        build::msi(&properties, "x64", build::ico(32, [10, 90, 200, 255])),
    );
    assert_eq!(
        library.fields("a.msi"),
        json!({
            "title": "某某软件", "vendor": "公司", "version": "2.0.1", "platform": "Windows",
            "architecture": "64 位", "installerType": "MSI", "requirement": "Windows 8.1 或更高",
            "releaseDate": "2023-11-14", "sourceUrl": "https://example.com",
        })
    );
    let output = json!({ "outputPath": library.0.join("out.png"), "maxEdge": 128 });
    assert_eq!(
        library.call("work.thumbnail", "a.msi", None, output),
        Ok(json!({ "width": 128, "height": 128 }))
    );
}

#[test]
fn an_msix_is_read_from_its_manifest() {
    let library = Library::new("msix");
    let manifest = r#"<?xml version="1.0"?><Package xmlns="http://schemas.microsoft.com/appx/manifest/foundation/windows10"
      xmlns:uap="http://schemas.microsoft.com/appx/manifest/uap/windows10">
      <Identity Name="Example.Paint" Version="5.1.0.0" Publisher="CN=Example, O=Example" ProcessorArchitecture="arm64"/>
      <Properties><DisplayName>ms-resource:AppName</DisplayName><PublisherDisplayName>Example Inc</PublisherDisplayName><Logo>Assets\Store.png</Logo></Properties>
      <Dependencies><TargetDeviceFamily Name="Windows.Desktop" MinVersion="10.0.17763.0"/></Dependencies>
      <Applications><Application><uap:VisualElements Square150x150Logo="Assets\Tile.png"/></Application></Applications></Package>"#;
    let files = [
        ("AppxManifest.xml", manifest.as_bytes().to_vec()),
        ("Assets/Tile.scale-100.png", png(10, [255, 0, 0, 255])),
        ("Assets/Tile.scale-400.png", png(64, [0, 0, 255, 255])),
    ];
    library.put("a.msix", build::zip(&files));
    assert_eq!(
        library.fields("a.msix"),
        json!({
            "title": "Paint", "vendor": "Example Inc", "version": "5.1.0", "platform": "Windows",
            "architecture": "ARM64", "installerType": "MSIX", "requirement": "Windows 10 1809 或更高",
        })
    );
    let output = library.0.join("out.png");
    library
        .call(
            "work.thumbnail",
            "a.msix",
            None,
            json!({ "outputPath": output, "maxEdge": 64 }),
        )
        .expect("drawn");
    let image = image::open(&output).expect("png").into_rgba8();
    assert_eq!(image.get_pixel(32, 32).0, [0, 0, 255, 255]);
}

#[test]
fn linux_packages_are_read() {
    let library = Library::new("linux");
    let control = "Package: foo\nVersion: 1:2.3.4-1ubuntu2\nArchitecture: arm64\nMaintainer: Foo Team <foo@example.com>\nDescription: short\n Version: 9\n";
    library.put("x.deb", build::deb(control, png(128, [0, 120, 250, 255])));
    assert_eq!(
        library.fields("x.deb"),
        json!({
            "title": "foo", "vendor": "Foo Team", "version": "2.3.4", "platform": "Linux",
            "architecture": "ARM64", "installerType": "DEB",
        })
    );
    let output = json!({ "outputPath": library.0.join("out.png") });
    assert_eq!(
        library.call("work.thumbnail", "x.deb", None, output.clone()),
        Ok(json!({ "width": 512, "height": 512 }))
    );
    let texts = [
        (1000, "bar"),
        (1001, "5.6"),
        (1011, "Bar Inc"),
        (1022, "x86_64"),
        (1014, "MIT"),
        (1020, "https://example.com"),
    ];
    library.put("y.rpm", build::rpm(&texts, 1_700_000_000));
    assert_eq!(
        library.fields("y.rpm"),
        json!({
            "title": "bar", "vendor": "Bar Inc", "version": "5.6", "platform": "Linux", "architecture": "64 位",
            "installerType": "RPM", "releaseDate": "2023-11-14", "license": "MIT", "sourceUrl": "https://example.com",
        })
    );
    assert_eq!(
        library.call("work.thumbnail", "y.rpm", None, output.clone()),
        Ok(json!({ "none": true }))
    );
    // 桌面文件是链接，图标也是链接。
    let desktop = b"[Desktop Entry]\nName=Viewer\nIcon=v\nX-AppImage-Version=0.9\n[Desktop Action a]\nName=No\n";
    let files = [
        ("a.desktop", b"->b.txt".to_vec()),
        ("b.txt", desktop.to_vec()),
        (".DirIcon", b"->v.png".to_vec()),
        ("v.png", png(64, [90, 0, 200, 255])),
    ];
    library.put("z.AppImage", build::appimage(&files));
    assert_eq!(
        library.fields("z.AppImage"),
        json!({
            "title": "Viewer", "version": "0.9", "platform": "Linux", "architecture": "ARM64", "installerType": "AppImage",
        })
    );
    assert_eq!(
        library.call("work.thumbnail", "z.AppImage", None, output),
        Ok(json!({ "width": 512, "height": 512 }))
    );
}

#[test]
fn a_mac_package_is_read_from_its_distribution() {
    let library = Library::new("pkg");
    let distribution = r#"<installer-gui-script><title>Tool 7.4.6</title><options hostArchitectures="x86_64,arm64"/>
      <product id="x" version="7.4.6"/><volume-check><allowed-os-versions><os-version min="12.0"/></allowed-os-versions></volume-check></installer-gui-script>"#;
    library.put("t.pkg", build::pkg(distribution));
    assert_eq!(
        library.fields("t.pkg"),
        json!({
            "title": "Tool", "version": "7.4.6", "platform": "macOS", "architecture": "通用",
            "installerType": "PKG", "requirement": "macOS 12.0 或更高",
        })
    );
    let coded = distribution.replace("Tool 7.4.6", "SU_TITLE");
    library.put("Other-1.0.pkg", build::pkg(&coded));
    assert_eq!(library.fields("Other-1.0.pkg")["title"], "Other");
}

/// 读过的不再读：有标题，有 `folderLevels`，或者标题正好和文件名一样但写着平台。
#[test]
fn files_already_read_are_left_alone() {
    let library = Library::new("again");
    library.put("Foo.exe", program("Foo", "V", "1.0"));
    let asked = |metadata: Value| library.sync_with(&[("Foo.exe", metadata)])["Foo.exe"].clone();
    for metadata in [
        json!({ "title": "我起的名字" }),
        json!({ "folderLevels": 0 }),
        json!({ "title": "Foo", "platform": "Windows" }),
    ] {
        assert_eq!(asked(metadata.clone()), Value::Null, "{metadata}");
    }
    // 入库时种下的标题是文件名，不算读过。
    for metadata in [
        json!({ "title": "Foo.exe" }),
        json!({ "title": "Foo" }),
        json!({}),
    ] {
        assert_eq!(asked(metadata.clone())["version"], "1.0", "{metadata}");
    }
}
