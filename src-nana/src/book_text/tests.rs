//! 排版：位置和页互相换得回来，换字号不丢位置，字画在正文的框里。

use std::sync::Arc;

use super::*;
use crate::backend::services::mutsuki_host::{
    BlockKind, PluginImage, TextPicture, TextSection, TextSpan,
};

const PAPER: Paper = Paper {
    paper: [0xfa, 0xf8, 0xf3],
    ink: [0x26, 0x24, 0x1f],
};

pub(crate) fn heading(text: &str) -> TextBlock {
    TextBlock {
        kind: BlockKind::Heading,
        level: 1,
        spans: vec![span(text)],
        ..TextBlock::default()
    }
}

pub(crate) fn paragraph(text: &str) -> TextBlock {
    TextBlock {
        spans: vec![span(text)],
        ..TextBlock::default()
    }
}

fn span(text: &str) -> TextSpan {
    TextSpan {
        text: text.into(),
        ..TextSpan::default()
    }
}

/// 几章一样长的书，每章 `paragraphs` 段。
pub(crate) fn sample(chapters: usize, paragraphs: usize) -> Contents {
    let names = (0..chapters).map(|index| format!("第{}章", index + 1));
    let outline = names
        .clone()
        .enumerate()
        .map(|(section, title)| TextHeading {
            title,
            level: 1,
            section,
            block: 0,
        });
    let sections = names
        .map(|name| {
            let line = "船开出去的时候雾还没有散。岸上的房子一间一间淡下去，先是杂货铺，然后是邮局的红屋顶。";
            let body = (0..paragraphs).map(|index| paragraph(&line.repeat(1 + index % 4)));
            std::iter::once(heading(&name)).chain(body).collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    let book = TextBook {
        sections: vec![TextSection::default(); chapters],
        outline: outline.collect(),
        language: Some("en".into()),
        cover: None,
        font: None,
    };
    Contents::new(book, sections, None).expect("有字")
}

fn setting(size: f32, flow: Flow) -> Setting {
    Setting {
        face: Typeface::Serif,
        size,
        leading: Leading::Normal,
        flow,
        page: if flow == Flow::Spread {
            (416.0, 576.0)
        } else {
            (720.0, 576.0)
        },
    }
}

fn no_picture(_: &str, _: u32) -> Result<PluginImage, String> {
    Err("没有图".into())
}

#[test]
fn a_place_is_written_and_read_back() {
    let place = Place {
        section: 2,
        block: 11,
        char: 39,
    };
    assert_eq!(place.label(), "第 3 节第 12 段第 40 字");
    assert_eq!(Place::parse(&place.label()), Some(place));
    assert_eq!(Place::parse("第 48 页"), None);
    assert_eq!(Place::parse("第 0 节第 1 段第 1 字"), None);
}

/// 画板上量的几个数。
#[test]
fn the_body_matches_the_drawing() {
    let area = paginate::body(&setting(16.0, Flow::Spread));
    assert_eq!((area.outer.round(), area.width), (64.0, 320.0));
    assert_eq!((area.top, (area.height / 30.0) as u32), (46.0, 15));
    let full = Setting {
        page: (720.0, 900.0),
        ..setting(20.0, Flow::Spread)
    };
    let area = paginate::body(&full);
    assert_eq!(area.width, 520.0);
    assert_eq!((area.height / 38.0) as u32, 19);
}

/// 每一页的开头都换得回那一页；一章另起一页；换了字号还在同一处附近。
#[test]
fn places_survive_a_change_of_size() {
    let contents = Arc::new(sample(3, 40));
    for flow in [Flow::Spread, Flow::Single, Flow::Strip] {
        let small = Typeset::new(contents.clone(), setting(16.0, flow));
        let large = Typeset::new(contents.clone(), setting(24.0, flow));
        assert!(large.pages.len() > small.pages.len());
        for index in 0..small.pages.len() {
            let place = small.place(index, 0.0);
            assert_eq!(small.find(place), (index, 0.0), "{flow:?} {place:?}");
            let (page, within) = large.find(place);
            let found = large.place(page, within);
            assert!(found <= place, "{found:?} {place:?}");
            assert!(large.find(place).0 <= large.page_at(f64::from(small.fraction(index))) + 1);
        }
        for heading in &contents.outline {
            let place = Place {
                section: heading.section,
                ..Place::default()
            };
            let (page, within) = small.find(place);
            assert_eq!((small.place(page, 0.0), within), (place, 0.0));
        }
        assert_eq!(small.fraction(0), 0.0);
        let parts = (0..small.pages.len()).map(|index| small.fraction(index));
        assert!(parts.collect::<Vec<_>>().is_sorted());
    }
}

/// 连着往下读时，一页中间的位置换字号也找得回来。
#[test]
fn a_strip_finds_the_middle_of_a_page() {
    let contents = Arc::new(sample(2, 40));
    let strip = Typeset::new(contents, setting(16.0, Flow::Strip));
    let place = strip.place(1, 0.5);
    let (page, within) = strip.find(place);
    assert_eq!(page, 1);
    assert!((within - 0.5).abs() < 0.05, "{within}");
}

/// 所有行都在正文的框里，没有丢字：各页的行首连起来正好是每一段的开头到末尾。
#[test]
fn nothing_is_lost_between_pages() {
    let contents = Arc::new(sample(2, 30));
    let typeset = Typeset::new(contents.clone(), setting(16.0, Flow::Spread));
    let area = paginate::body(&typeset.setting);
    let mut next = 0;
    let mut current = (0, 0);
    for page in &typeset.pages {
        for piece in &page.pieces {
            let paginate::PieceKind::Lines { from, lines } = &piece.kind else {
                panic!("只有字");
            };
            if (piece.section, piece.block) != current {
                current = (piece.section, piece.block);
                next = 0;
            }
            assert_eq!(*from, next, "行接得上");
            next += lines.len();
            let (_, last) = lines.last().expect("有行");
            assert!(piece.y + last <= area.height, "{piece:?}");
        }
    }
    assert!(
        typeset
            .pages
            .last()
            .is_some_and(|page| page.before < contents.total)
    );
}

/// 字落在正文的框里，四边是干净的纸；放大一倍画出来大一倍。
#[test]
fn ink_stays_inside_the_body() {
    let contents = Arc::new(sample(1, 30));
    let typeset = Typeset::new(contents, setting(16.0, Flow::Single));
    let area = paginate::body(&typeset.setting);
    let page = draw(&typeset, 0, (PAPER, true), 1.0, &no_picture).expect("画出来");
    assert_eq!((page.width, page.height), (720, 576));
    let mut inked = 0;
    for (index, pixel) in page.rgba.chunks_exact(4).enumerate() {
        if pixel[..3] == PAPER.paper {
            continue;
        }
        inked += 1;
        let (x, y) = ((index % 720) as f32, (index / 720) as f32);
        assert!(
            x >= area.outer - 2.0 && x <= area.outer + area.width + 2.0,
            "{x} {y}"
        );
        assert!(
            y >= area.top - 2.0 && y <= area.top + area.height + 2.0,
            "{x} {y}"
        );
    }
    assert!(inked > 1000, "{inked}");
    let twice = draw(&typeset, 0, (PAPER, true), 2.0, &no_picture).expect("画出来");
    assert_eq!((twice.width, twice.height), (1440, 1152));
}

/// 图缩进正文的宽，单独一页时在正中；取不出来时垫一块，别的字照画。
#[test]
fn a_picture_alone_sits_in_the_middle() {
    let picture = TextBlock {
        kind: BlockKind::Image,
        picture: Some(TextPicture {
            name: "a.png".into(),
            width: 1600,
            height: 800,
        }),
        ..TextBlock::default()
    };
    let book = TextBook {
        sections: vec![TextSection::default(); 2],
        outline: Vec::new(),
        language: None,
        cover: None,
        font: None,
    };
    let sections = vec![vec![picture], vec![paragraph("正文")]];
    let contents = Arc::new(Contents::new(book, sections, None).expect("有图"));
    let typeset = Typeset::new(contents, setting(16.0, Flow::Single));
    assert_eq!(typeset.pages.len(), 2);
    let paginate::PieceKind::Picture { size } = typeset.pages[0].pieces[0].kind else {
        panic!("是图");
    };
    let area = paginate::body(&typeset.setting);
    assert_eq!(size.0, area.width);
    let red = |_: &str, _: u32| {
        let image = image::RgbImage::from_pixel(8, 4, image::Rgb([200, 0, 0]));
        Ok(PluginImage {
            image: image.into(),
            width: 8,
            height: 4,
        })
    };
    let page = draw(&typeset, 0, (PAPER, true), 1.0, &red).expect("画出来");
    let middle = ((area.top + area.height / 2.0) as usize * 720 + 360) * 4;
    assert_eq!(page.rgba[middle..middle + 3], [200, 0, 0]);
    assert!(draw(&typeset, 0, (PAPER, true), 1.0, &no_picture).is_ok());
    assert!(draw(&typeset, 9, (PAPER, true), 1.0, &no_picture).is_err());
}

/// 没有字也没有图的书说打不开。
#[test]
fn an_empty_book_says_so() {
    let book = TextBook {
        sections: Vec::new(),
        outline: Vec::new(),
        language: None,
        cover: None,
        font: None,
    };
    let error = Contents::new(book, vec![vec![paragraph("  ")]], None).expect_err("空的");
    assert_eq!(error, "书里没有文字");
}

/// 坏字体不影响排版，换成宋体。
#[test]
fn a_broken_font_falls_back() {
    let mut contents = sample(1, 3);
    contents.font = Some(Arc::new(vec![1, 2, 3]));
    assert!(contents.has_font());
    let own = Setting {
        face: Typeface::Own,
        ..setting(16.0, Flow::Single)
    };
    let typeset = Typeset::new(Arc::new(contents), own);
    assert!(!typeset.pages.is_empty());
}
