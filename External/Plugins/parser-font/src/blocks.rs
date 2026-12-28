//! Unicode 区块的中文名，和它们在字符页上归到哪一组。

use serde::Serialize;

use crate::charset::Charset;

/// 字符页的一组。先后就是显示的先后。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Set {
    Han,
    Kana,
    Hangul,
    Bopomofo,
    Latin,
    Greek,
    Cyrillic,
    Arabic,
    Hebrew,
    Thai,
    Indic,
    Other,
    Ancient,
    Emoji,
    Marks,
    Private,
}

impl Set {
    fn title(self) -> &'static str {
        match self {
            Self::Han => "汉字",
            Self::Kana => "假名",
            Self::Hangul => "韩文",
            Self::Bopomofo => "注音符号",
            Self::Latin => "拉丁字母",
            Self::Greek => "希腊字母",
            Self::Cyrillic => "西里尔字母",
            Self::Arabic => "阿拉伯字母",
            Self::Hebrew => "希伯来字母",
            Self::Thai => "泰文",
            Self::Indic => "南亚文字",
            Self::Other => "其他文字",
            Self::Ancient => "古代文字",
            Self::Emoji => "表情和图画",
            Self::Marks => "标点和符号",
            Self::Private => "自定义字符",
        }
    }
}

/// 收了哪些字：一组，里面一个区块一段。
#[derive(Debug, Serialize)]
pub struct SetReport {
    #[serde(skip)]
    pub set: Option<Set>,
    pub title: &'static str,
    pub blocks: Vec<BlockReport>,
}

#[derive(Debug, Serialize)]
pub struct BlockReport {
    pub title: &'static str,
    pub ranges: Vec<(u32, u32)>,
}

impl SetReport {
    pub fn count(&self) -> u32 {
        let ranges = self.blocks.iter().flat_map(|block| &block.ranges);
        ranges.map(|(first, last)| last - first + 1).sum()
    }

    pub fn chars(&self) -> impl Iterator<Item = char> + '_ {
        let ranges = self.blocks.iter().flat_map(|block| &block.ranges);
        ranges.flat_map(|(first, last)| (*first..=*last).filter_map(char::from_u32))
    }
}

/// 把收的字按区块切开、归组。`budget` 是还能写多少段，用完就停。
///
/// 区块表和收字都按码位排好，两边各走一遍就分完。
pub fn group(charset: &Charset, budget: &mut usize) -> Vec<SetReport> {
    let mut sets = std::collections::BTreeMap::<Set, Vec<BlockReport>>::new();
    let mut at = 0;
    for &(mut first, last) in charset.ranges() {
        while first <= last {
            while BLOCKS.get(at).is_some_and(|block| block.1 < first) {
                at += 1;
            }
            // 落在两个区块之间的码位还没有名字，算到下一个区块开头为止。
            let (end, set, title) = match BLOCKS.get(at) {
                Some(&(start, end, set, title)) if start <= first => (end, set, title),
                Some(&(start, ..)) => (start - 1, Set::Other, UNNAMED),
                None => (u32::MAX, Set::Other, UNNAMED),
            };
            if *budget == 0 {
                eprintln!("font covers too many separate ranges, the rest is left out");
                return reports(sets);
            }
            *budget -= 1;
            let end = end.min(last);
            let blocks = sets.entry(set).or_default();
            match blocks.last_mut().filter(|block| block.title == title) {
                Some(block) => block.ranges.push((first, end)),
                None => blocks.push(BlockReport {
                    title,
                    ranges: vec![(first, end)],
                }),
            }
            first = end + 1;
        }
    }
    reports(sets)
}

fn reports(sets: std::collections::BTreeMap<Set, Vec<BlockReport>>) -> Vec<SetReport> {
    let report = |(set, blocks): (Set, _)| SetReport {
        set: Some(set),
        title: set.title(),
        blocks,
    };
    sets.into_iter().map(report).collect()
}

const UNNAMED: &str = "没有归类的字符";

use Set::*;

/// 区块的首尾码位、归到哪一组、中文名，按码位排好。
const BLOCKS: &[(u32, u32, Set, &str)] = &[
    (0x0000, 0x007F, Latin, "基本拉丁字母"),
    (0x0080, 0x00FF, Latin, "拉丁字母补充"),
    (0x0100, 0x017F, Latin, "拉丁字母扩展A"),
    (0x0180, 0x024F, Latin, "拉丁字母扩展B"),
    (0x0250, 0x02AF, Latin, "国际音标"),
    (0x02B0, 0x02FF, Marks, "占位修饰符号"),
    (0x0300, 0x036F, Marks, "组合附加符号"),
    (0x0370, 0x03FF, Greek, "希腊字母和科普特字母"),
    (0x0400, 0x04FF, Cyrillic, "西里尔字母"),
    (0x0500, 0x052F, Cyrillic, "西里尔字母补充"),
    (0x0530, 0x058F, Other, "亚美尼亚字母"),
    (0x0590, 0x05FF, Hebrew, "希伯来字母"),
    (0x0600, 0x06FF, Arabic, "阿拉伯字母"),
    (0x0700, 0x074F, Other, "叙利亚字母"),
    (0x0750, 0x077F, Arabic, "阿拉伯字母补充"),
    (0x0780, 0x07BF, Other, "塔纳字母"),
    (0x07C0, 0x07FF, Other, "西非书面字母"),
    (0x0800, 0x083F, Other, "撒马利亚字母"),
    (0x0840, 0x085F, Other, "曼达字母"),
    (0x0860, 0x086F, Other, "叙利亚字母补充"),
    (0x0870, 0x089F, Arabic, "阿拉伯字母扩展B"),
    (0x08A0, 0x08FF, Arabic, "阿拉伯字母扩展A"),
    (0x0900, 0x097F, Indic, "天城文"),
    (0x0980, 0x09FF, Indic, "孟加拉文"),
    (0x0A00, 0x0A7F, Indic, "古木基文"),
    (0x0A80, 0x0AFF, Indic, "古吉拉特文"),
    (0x0B00, 0x0B7F, Indic, "奥里亚文"),
    (0x0B80, 0x0BFF, Indic, "泰米尔文"),
    (0x0C00, 0x0C7F, Indic, "泰卢固文"),
    (0x0C80, 0x0CFF, Indic, "卡纳达文"),
    (0x0D00, 0x0D7F, Indic, "马拉雅拉姆文"),
    (0x0D80, 0x0DFF, Indic, "僧伽罗文"),
    (0x0E00, 0x0E7F, Thai, "泰文"),
    (0x0E80, 0x0EFF, Other, "老挝文"),
    (0x0F00, 0x0FFF, Other, "藏文"),
    (0x1000, 0x109F, Other, "缅甸文"),
    (0x10A0, 0x10FF, Other, "格鲁吉亚字母"),
    (0x1100, 0x11FF, Hangul, "谚文字母"),
    (0x1200, 0x137F, Other, "吉兹字母"),
    (0x1380, 0x139F, Other, "吉兹字母补充"),
    (0x13A0, 0x13FF, Other, "切罗基文"),
    (0x1400, 0x167F, Other, "加拿大原住民音节文字"),
    (0x1680, 0x169F, Ancient, "欧甘字母"),
    (0x16A0, 0x16FF, Ancient, "卢恩字母"),
    (0x1700, 0x171F, Other, "他加禄文"),
    (0x1720, 0x173F, Other, "哈努诺文"),
    (0x1740, 0x175F, Other, "布希德文"),
    (0x1760, 0x177F, Other, "塔格班瓦文"),
    (0x1780, 0x17FF, Other, "高棉文"),
    (0x1800, 0x18AF, Other, "蒙古文"),
    (0x18B0, 0x18FF, Other, "加拿大原住民音节文字扩展"),
    (0x1900, 0x194F, Other, "林布文"),
    (0x1950, 0x197F, Other, "德宏傣文"),
    (0x1980, 0x19DF, Other, "新傣仂文"),
    (0x19E0, 0x19FF, Other, "高棉文符号"),
    (0x1A00, 0x1A1F, Other, "布吉文"),
    (0x1A20, 0x1AAF, Other, "老傣文"),
    (0x1AB0, 0x1AFF, Marks, "组合附加符号扩展"),
    (0x1B00, 0x1B7F, Other, "巴厘文"),
    (0x1B80, 0x1BBF, Other, "巽他文"),
    (0x1BC0, 0x1BFF, Other, "巴塔克文"),
    (0x1C00, 0x1C4F, Other, "雷布查文"),
    (0x1C50, 0x1C7F, Other, "桑塔利文"),
    (0x1C80, 0x1C8F, Cyrillic, "西里尔字母扩展C"),
    (0x1C90, 0x1CBF, Other, "格鲁吉亚字母扩展"),
    (0x1CC0, 0x1CCF, Other, "巽他文补充"),
    (0x1CD0, 0x1CFF, Indic, "吠陀扩展"),
    (0x1D00, 0x1D7F, Latin, "音标扩展"),
    (0x1D80, 0x1DBF, Latin, "音标扩展补充"),
    (0x1DC0, 0x1DFF, Marks, "组合附加符号补充"),
    (0x1E00, 0x1EFF, Latin, "拉丁字母扩展附加"),
    (0x1F00, 0x1FFF, Greek, "希腊字母扩展"),
    (0x2000, 0x206F, Marks, "常用标点"),
    (0x2070, 0x209F, Marks, "上标和下标"),
    (0x20A0, 0x20CF, Marks, "货币符号"),
    (0x20D0, 0x20FF, Marks, "组合用记号"),
    (0x2100, 0x214F, Marks, "字母式符号"),
    (0x2150, 0x218F, Marks, "数字形式"),
    (0x2190, 0x21FF, Marks, "箭头"),
    (0x2200, 0x22FF, Marks, "数学运算符"),
    (0x2300, 0x23FF, Marks, "杂项技术符号"),
    (0x2400, 0x243F, Marks, "控制图符"),
    (0x2440, 0x245F, Marks, "光学识别符"),
    (0x2460, 0x24FF, Marks, "带圈字母数字"),
    (0x2500, 0x257F, Marks, "制表符"),
    (0x2580, 0x259F, Marks, "方块元素"),
    (0x25A0, 0x25FF, Marks, "几何图形"),
    (0x2600, 0x26FF, Marks, "杂项符号"),
    (0x2700, 0x27BF, Marks, "装饰符号"),
    (0x27C0, 0x27EF, Marks, "杂项数学符号A"),
    (0x27F0, 0x27FF, Marks, "追加箭头A"),
    (0x2800, 0x28FF, Marks, "盲文点字"),
    (0x2900, 0x297F, Marks, "追加箭头B"),
    (0x2980, 0x29FF, Marks, "杂项数学符号B"),
    (0x2A00, 0x2AFF, Marks, "追加数学运算符"),
    (0x2B00, 0x2BFF, Marks, "杂项符号和箭头"),
    (0x2C00, 0x2C5F, Ancient, "格拉哥里字母"),
    (0x2C60, 0x2C7F, Latin, "拉丁字母扩展C"),
    (0x2C80, 0x2CFF, Other, "科普特字母"),
    (0x2D00, 0x2D2F, Other, "格鲁吉亚字母补充"),
    (0x2D30, 0x2D7F, Other, "提非纳字母"),
    (0x2D80, 0x2DDF, Other, "吉兹字母扩展"),
    (0x2DE0, 0x2DFF, Cyrillic, "西里尔字母扩展A"),
    (0x2E00, 0x2E7F, Marks, "追加标点"),
    (0x2E80, 0x2EFF, Han, "中日韩部首补充"),
    (0x2F00, 0x2FDF, Han, "康熙部首"),
    (0x2FF0, 0x2FFF, Han, "表意文字描述符"),
    (0x3000, 0x303F, Marks, "中日韩符号和标点"),
    (0x3040, 0x309F, Kana, "平假名"),
    (0x30A0, 0x30FF, Kana, "片假名"),
    (0x3100, 0x312F, Bopomofo, "注音符号"),
    (0x3130, 0x318F, Hangul, "谚文兼容字母"),
    (0x3190, 0x319F, Han, "日文汉文训读符号"),
    (0x31A0, 0x31BF, Bopomofo, "注音符号扩展"),
    (0x31C0, 0x31EF, Han, "中日韩笔画"),
    (0x31F0, 0x31FF, Kana, "片假名音标扩展"),
    (0x3200, 0x32FF, Marks, "带圈中日韩字母和月份"),
    (0x3300, 0x33FF, Marks, "中日韩兼容字符"),
    (0x3400, 0x4DBF, Han, "中日韩统一表意文字扩展A"),
    (0x4DC0, 0x4DFF, Marks, "易经六十四卦符号"),
    (0x4E00, 0x9FFF, Han, "中日韩统一表意文字"),
    (0xA000, 0xA48F, Other, "彝文音节"),
    (0xA490, 0xA4CF, Other, "彝文字根"),
    (0xA4D0, 0xA4FF, Other, "傈僳文"),
    (0xA500, 0xA63F, Other, "瓦伊文"),
    (0xA640, 0xA69F, Cyrillic, "西里尔字母扩展B"),
    (0xA6A0, 0xA6FF, Other, "巴穆姆文"),
    (0xA700, 0xA71F, Marks, "声调修饰符号"),
    (0xA720, 0xA7FF, Latin, "拉丁字母扩展D"),
    (0xA800, 0xA82F, Indic, "锡尔赫特文"),
    (0xA830, 0xA83F, Indic, "通用印度数字"),
    (0xA840, 0xA87F, Ancient, "八思巴文"),
    (0xA880, 0xA8DF, Indic, "索拉什特拉文"),
    (0xA8E0, 0xA8FF, Indic, "天城文扩展"),
    (0xA900, 0xA92F, Other, "克耶文"),
    (0xA930, 0xA95F, Other, "勒姜文"),
    (0xA960, 0xA97F, Hangul, "谚文字母扩展A"),
    (0xA980, 0xA9DF, Other, "爪哇文"),
    (0xA9E0, 0xA9FF, Other, "缅甸文扩展B"),
    (0xAA00, 0xAA5F, Other, "占文"),
    (0xAA60, 0xAA7F, Other, "缅甸文扩展A"),
    (0xAA80, 0xAADF, Other, "越南傣文"),
    (0xAAE0, 0xAAFF, Indic, "曼尼普尔文扩展"),
    (0xAB00, 0xAB2F, Other, "吉兹字母扩展A"),
    (0xAB30, 0xAB6F, Latin, "拉丁字母扩展E"),
    (0xAB70, 0xABBF, Other, "切罗基文补充"),
    (0xABC0, 0xABFF, Indic, "曼尼普尔文"),
    (0xAC00, 0xD7AF, Hangul, "谚文音节"),
    (0xD7B0, 0xD7FF, Hangul, "谚文字母扩展B"),
    (0xE000, 0xF8FF, Private, "自定义区"),
    (0xF900, 0xFAFF, Han, "中日韩兼容表意文字"),
    (0xFB00, 0xFB4F, Latin, "字母表达形式"),
    (0xFB50, 0xFDFF, Arabic, "阿拉伯字母表达形式A"),
    (0xFE00, 0xFE0F, Marks, "变体选择符"),
    (0xFE10, 0xFE1F, Marks, "竖排标点"),
    (0xFE20, 0xFE2F, Marks, "组合半角记号"),
    (0xFE30, 0xFE4F, Marks, "中日韩兼容形式"),
    (0xFE50, 0xFE6F, Marks, "小写变体"),
    (0xFE70, 0xFEFF, Arabic, "阿拉伯字母表达形式B"),
    (0xFF00, 0xFFEF, Marks, "半角和全角字符"),
    (0xFFF0, 0xFFFF, Marks, "特殊字符"),
    (0x10000, 0x1007F, Ancient, "线形文字B音节"),
    (0x10080, 0x100FF, Ancient, "线形文字B表意文字"),
    (0x10100, 0x1013F, Ancient, "爱琴数字"),
    (0x10140, 0x1018F, Ancient, "古希腊数字"),
    (0x10190, 0x101CF, Ancient, "古代符号"),
    (0x101D0, 0x101FF, Ancient, "费斯托斯圆盘"),
    (0x10280, 0x1029F, Ancient, "吕基亚字母"),
    (0x102A0, 0x102DF, Ancient, "卡里亚字母"),
    (0x102E0, 0x102FF, Ancient, "科普特闰余数字"),
    (0x10300, 0x1032F, Ancient, "古意大利字母"),
    (0x10330, 0x1034F, Ancient, "哥特字母"),
    (0x10350, 0x1037F, Ancient, "古彼尔姆文"),
    (0x10380, 0x1039F, Ancient, "乌加里特文"),
    (0x103A0, 0x103DF, Ancient, "古波斯文"),
    (0x10400, 0x1044F, Other, "德瑟雷特字母"),
    (0x10450, 0x1047F, Other, "萧伯纳字母"),
    (0x10480, 0x104AF, Other, "奥斯曼亚字母"),
    (0x104B0, 0x104FF, Other, "欧塞奇字母"),
    (0x10500, 0x1052F, Other, "爱尔巴桑字母"),
    (0x10530, 0x1056F, Ancient, "高加索阿尔巴尼亚字母"),
    (0x10570, 0x105BF, Other, "维斯库奇字母"),
    (0x105C0, 0x105FF, Ancient, "托德里字母"),
    (0x10600, 0x1077F, Ancient, "线形文字A"),
    (0x10780, 0x107BF, Latin, "拉丁字母扩展F"),
    (0x10800, 0x1083F, Ancient, "塞浦路斯音节文字"),
    (0x10840, 0x1085F, Ancient, "帝国亚拉姆字母"),
    (0x10860, 0x1087F, Ancient, "帕尔米拉字母"),
    (0x10880, 0x108AF, Ancient, "纳巴泰字母"),
    (0x108E0, 0x108FF, Ancient, "哈特拉字母"),
    (0x10900, 0x1091F, Ancient, "腓尼基字母"),
    (0x10920, 0x1093F, Ancient, "吕底亚字母"),
    (0x10940, 0x1095F, Ancient, "西代提字母"),
    (0x10980, 0x1099F, Ancient, "麦罗埃圣书体"),
    (0x109A0, 0x109FF, Ancient, "麦罗埃草书体"),
    (0x10A00, 0x10A5F, Ancient, "佉卢文"),
    (0x10A60, 0x10A7F, Ancient, "古南阿拉伯字母"),
    (0x10A80, 0x10A9F, Ancient, "古北阿拉伯字母"),
    (0x10AC0, 0x10AFF, Ancient, "摩尼字母"),
    (0x10B00, 0x10B3F, Ancient, "阿维斯陀字母"),
    (0x10B40, 0x10B5F, Ancient, "碑铭帕提亚文"),
    (0x10B60, 0x10B7F, Ancient, "碑铭巴列维文"),
    (0x10B80, 0x10BAF, Ancient, "诗篇巴列维文"),
    (0x10C00, 0x10C4F, Ancient, "古突厥文"),
    (0x10C80, 0x10CFF, Ancient, "古匈牙利字母"),
    (0x10D00, 0x10D3F, Other, "哈乃斐罗兴亚文"),
    (0x10D40, 0x10D8F, Other, "加拉伊字母"),
    (0x10E60, 0x10E7F, Ancient, "鲁米数字"),
    (0x10E80, 0x10EBF, Other, "雅兹迪字母"),
    (0x10EC0, 0x10EFF, Arabic, "阿拉伯字母扩展C"),
    (0x10F00, 0x10F2F, Ancient, "古粟特文"),
    (0x10F30, 0x10F6F, Ancient, "粟特文"),
    (0x10F70, 0x10FAF, Ancient, "回鹘文"),
    (0x10FB0, 0x10FDF, Ancient, "花剌子模文"),
    (0x10FE0, 0x10FFF, Ancient, "埃利迈文"),
    (0x11000, 0x1107F, Ancient, "婆罗米文"),
    (0x11080, 0x110CF, Indic, "凯提文"),
    (0x110D0, 0x110FF, Indic, "索拉僧平文"),
    (0x11100, 0x1114F, Indic, "查克马文"),
    (0x11150, 0x1117F, Indic, "马哈贾尼文"),
    (0x11180, 0x111DF, Indic, "夏拉达文"),
    (0x111E0, 0x111FF, Indic, "古僧伽罗数字"),
    (0x11200, 0x1124F, Indic, "可吉文"),
    (0x11280, 0x112AF, Indic, "木尔坦文"),
    (0x112B0, 0x112FF, Indic, "库达瓦迪文"),
    (0x11300, 0x1137F, Ancient, "格兰塔文"),
    (0x11380, 0x113FF, Indic, "图鲁文"),
    (0x11400, 0x1147F, Indic, "尼瓦尔文"),
    (0x11480, 0x114DF, Indic, "底罗仆多文"),
    (0x11580, 0x115FF, Ancient, "悉昙文"),
    (0x11600, 0x1165F, Indic, "莫迪文"),
    (0x11660, 0x1167F, Other, "蒙古文补充"),
    (0x11680, 0x116CF, Indic, "塔克里文"),
    (0x116D0, 0x116FF, Other, "缅甸文扩展C"),
    (0x11700, 0x1174F, Indic, "阿洪姆文"),
    (0x11800, 0x1184F, Indic, "多格拉文"),
    (0x118A0, 0x118FF, Indic, "瓦兰齐地文"),
    (0x11900, 0x1195F, Indic, "迪维西阿库鲁文"),
    (0x119A0, 0x119FF, Indic, "南迪城文"),
    (0x11A00, 0x11A4F, Other, "札那巴札尔方形字母"),
    (0x11A50, 0x11AAF, Other, "索永布文"),
    (0x11AB0, 0x11ABF, Other, "加拿大原住民音节文字扩展A"),
    (0x11AC0, 0x11AFF, Other, "包钦豪文"),
    (0x11B00, 0x11B5F, Indic, "天城文扩展A"),
    (0x11B60, 0x11B7F, Indic, "夏拉达文补充"),
    (0x11BC0, 0x11BFF, Indic, "苏努瓦尔文"),
    (0x11C00, 0x11C6F, Ancient, "拜克舒基文"),
    (0x11C70, 0x11CBF, Ancient, "玛钦文"),
    (0x11D00, 0x11D5F, Indic, "马萨拉姆贡德文"),
    (0x11D60, 0x11DAF, Indic, "贡贾拉贡德文"),
    (0x11DB0, 0x11DEF, Indic, "托隆西基文"),
    (0x11EE0, 0x11EFF, Other, "望加锡文"),
    (0x11F00, 0x11F5F, Ancient, "卡维文"),
    (0x11FB0, 0x11FBF, Other, "傈僳文补充"),
    (0x11FC0, 0x11FFF, Indic, "泰米尔文补充"),
    (0x12000, 0x123FF, Ancient, "楔形文字"),
    (0x12400, 0x1247F, Ancient, "楔形文字数字和标点"),
    (0x12480, 0x1254F, Ancient, "早王朝楔形文字"),
    (0x12F90, 0x12FFF, Ancient, "塞浦路斯米诺斯文字"),
    (0x13000, 0x1342F, Ancient, "埃及圣书体"),
    (0x13430, 0x1345F, Ancient, "埃及圣书体格式控制符"),
    (0x13460, 0x143FF, Ancient, "埃及圣书体扩展A"),
    (0x14400, 0x1467F, Ancient, "安纳托利亚象形文字"),
    (0x16100, 0x1613F, Indic, "古隆文"),
    (0x16800, 0x16A3F, Other, "巴穆姆文补充"),
    (0x16A40, 0x16A6F, Other, "默文"),
    (0x16A70, 0x16ACF, Other, "坦萨文"),
    (0x16AD0, 0x16AFF, Other, "巴萨瓦文"),
    (0x16B00, 0x16B8F, Other, "杨松录苗文"),
    (0x16D40, 0x16D7F, Indic, "基拉特拉伊文"),
    (0x16E40, 0x16E9F, Other, "梅德法伊德林文"),
    (0x16EA0, 0x16EDF, Other, "贝里亚字母"),
    (0x16F00, 0x16F9F, Other, "柏格理苗文"),
    (0x16FE0, 0x16FFF, Marks, "表意符号和标点"),
    (0x17000, 0x187FF, Ancient, "西夏文"),
    (0x18800, 0x18AFF, Ancient, "西夏文部件"),
    (0x18B00, 0x18CFF, Ancient, "契丹小字"),
    (0x18D00, 0x18D7F, Ancient, "西夏文补充"),
    (0x18D80, 0x18DFF, Ancient, "西夏文部件补充"),
    (0x1AFF0, 0x1AFFF, Kana, "假名扩展B"),
    (0x1B000, 0x1B0FF, Kana, "假名补充"),
    (0x1B100, 0x1B12F, Kana, "假名扩展A"),
    (0x1B130, 0x1B16F, Kana, "小写假名扩展"),
    (0x1B170, 0x1B2FF, Other, "女书"),
    (0x1BC00, 0x1BC9F, Other, "杜普雷严速记"),
    (0x1BCA0, 0x1BCAF, Other, "速记格式控制符"),
    (0x1CC00, 0x1CEBF, Marks, "旧式计算机符号补充"),
    (0x1CEC0, 0x1CEFF, Marks, "杂项符号补充"),
    (0x1CF00, 0x1CFCF, Marks, "兹纳门尼记谱符号"),
    (0x1D000, 0x1D0FF, Marks, "拜占庭音乐符号"),
    (0x1D100, 0x1D1FF, Marks, "音乐符号"),
    (0x1D200, 0x1D24F, Marks, "古希腊音乐记号"),
    (0x1D2C0, 0x1D2DF, Marks, "卡克托维克数字"),
    (0x1D2E0, 0x1D2FF, Marks, "玛雅数字"),
    (0x1D300, 0x1D35F, Marks, "太玄经符号"),
    (0x1D360, 0x1D37F, Marks, "算筹"),
    (0x1D400, 0x1D7FF, Marks, "数学字母数字"),
    (0x1D800, 0x1DAAF, Marks, "萨顿手语符号"),
    (0x1DF00, 0x1DFFF, Latin, "拉丁字母扩展G"),
    (0x1E000, 0x1E02F, Ancient, "格拉哥里字母补充"),
    (0x1E030, 0x1E08F, Cyrillic, "西里尔字母扩展D"),
    (0x1E100, 0x1E14F, Other, "尼亚肯苗文"),
    (0x1E290, 0x1E2BF, Other, "托托文"),
    (0x1E2C0, 0x1E2FF, Other, "万秋文"),
    (0x1E4D0, 0x1E4FF, Other, "蒙达里文"),
    (0x1E5D0, 0x1E5FF, Indic, "翁奥纳尔文"),
    (0x1E6C0, 0x1E6FF, Other, "傣约文"),
    (0x1E7E0, 0x1E7FF, Other, "吉兹字母扩展B"),
    (0x1E800, 0x1E8DF, Other, "门德文"),
    (0x1E900, 0x1E95F, Other, "阿德拉姆字母"),
    (0x1EC70, 0x1ECBF, Marks, "印度西亚格数字"),
    (0x1ED00, 0x1ED4F, Marks, "奥斯曼西亚格数字"),
    (0x1EE00, 0x1EEFF, Arabic, "阿拉伯数学字母"),
    (0x1F000, 0x1F02F, Marks, "麻将牌"),
    (0x1F030, 0x1F09F, Marks, "多米诺骨牌"),
    (0x1F0A0, 0x1F0FF, Marks, "扑克牌"),
    (0x1F100, 0x1F1FF, Marks, "带圈字母数字补充"),
    (0x1F200, 0x1F2FF, Marks, "带圈表意文字补充"),
    (0x1F300, 0x1F5FF, Emoji, "杂项符号和图画"),
    (0x1F600, 0x1F64F, Emoji, "表情"),
    (0x1F650, 0x1F67F, Marks, "装饰图案"),
    (0x1F680, 0x1F6FF, Emoji, "交通和地图符号"),
    (0x1F700, 0x1F77F, Marks, "炼金术符号"),
    (0x1F780, 0x1F7FF, Marks, "几何图形扩展"),
    (0x1F800, 0x1F8FF, Marks, "追加箭头C"),
    (0x1F900, 0x1F9FF, Emoji, "追加符号和图画"),
    (0x1FA00, 0x1FA6F, Marks, "国际象棋符号"),
    (0x1FA70, 0x1FAFF, Emoji, "符号和图画扩展A"),
    (0x1FB00, 0x1FBFF, Marks, "旧式计算机符号"),
    (0x20000, 0x2A6DF, Han, "中日韩统一表意文字扩展B"),
    (0x2A700, 0x2B73F, Han, "中日韩统一表意文字扩展C"),
    (0x2B740, 0x2B81F, Han, "中日韩统一表意文字扩展D"),
    (0x2B820, 0x2CEAF, Han, "中日韩统一表意文字扩展E"),
    (0x2CEB0, 0x2EBEF, Han, "中日韩统一表意文字扩展F"),
    (0x2EBF0, 0x2EE5F, Han, "中日韩统一表意文字扩展I"),
    (0x2F800, 0x2FA1F, Han, "中日韩兼容表意文字补充"),
    (0x30000, 0x3134F, Han, "中日韩统一表意文字扩展G"),
    (0x31350, 0x323AF, Han, "中日韩统一表意文字扩展H"),
    (0x323B0, 0x3347F, Han, "中日韩统一表意文字扩展J"),
    (0xE0000, 0xE007F, Marks, "标签"),
    (0xE0100, 0xE01EF, Marks, "变体选择符补充"),
    (0xF0000, 0xFFFFF, Private, "自定义区补充A"),
    (0x100000, 0x10FFFF, Private, "自定义区补充B"),
];

#[cfg(test)]
mod tests {
    use super::*;

    /// 区块按码位排好、不重叠，名字不重复。
    #[test]
    fn blocks_are_sorted_and_named_once() {
        assert!(BLOCKS.iter().all(|(first, last, ..)| first <= last));
        assert!(BLOCKS.windows(2).all(|pair| pair[0].1 < pair[1].0));
        let names = BLOCKS.iter().map(|block| block.3);
        let unique = names.collect::<std::collections::HashSet<_>>();
        assert_eq!(unique.len(), BLOCKS.len());
    }

    /// 跨区块的一段切开归组，段数用完就停。
    #[test]
    fn ranges_are_split_at_block_borders() {
        let charset = Charset::from_ranges(vec![(0x41, 0xC0), (0x4E00, 0x4E05), (0xE000, 0xE000)]);
        let sets = group(&charset, &mut 100);
        let titles = sets.iter().map(|set| set.title).collect::<Vec<_>>();
        assert_eq!(titles, ["汉字", "拉丁字母", "自定义字符"]);
        assert_eq!(sets[1].blocks[0].ranges, [(0x41, 0x7E)]);
        assert_eq!(sets[1].blocks[1].ranges, [(0xA0, 0xC0)]);
        assert_eq!(group(&charset, &mut 2).len(), 1);
    }
}
