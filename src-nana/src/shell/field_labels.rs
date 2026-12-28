//! 元数据键的中文名和值的写法：修改历史、资源库类型的字段和列共用。
//!
//! 收录内置资源库类型（`External/Plugins/library-*`）声明的字段、编辑器自己的字段和后端种下的字段。
//! 第三方插件带来的键查不到，按原样显示键名。

use serde_json::Value;

/// 元数据值算不算填了：`null`、空文字、空数组和空对象不算。
pub(super) fn present_value(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::String(text) => !text.trim().is_empty(),
        Value::Array(items) => !items.is_empty(),
        Value::Object(items) => !items.is_empty(),
        Value::Bool(_) | Value::Number(_) => true,
    }
}

/// 列表里的一个元数据值写成一行字。时长、比特率这些带单位的数写成人看的样子，没填的是空串。
pub(super) fn field_text(key: &str, value: &Value) -> String {
    let number = value
        .as_f64()
        .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()));
    match (key, number) {
        ("durationMs" | "trackDurationMs", Some(ms)) if ms >= 0.0 => {
            let seconds = (ms / 1000.0).round() as u64;
            let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
            return if hours > 0 {
                format!("{hours}:{minutes:02}:{seconds:02}")
            } else {
                format!("{minutes}:{seconds:02}")
            };
        }
        ("totalExpandedSize", Some(bytes)) if bytes >= 0.0 => {
            return super::admin::human_bytes(bytes as u64);
        }
        ("progressPercent", Some(percent)) => return format!("{}%", percent.round()),
        ("bitrate", Some(rate)) => return format!("{rate} kbps"),
        ("sampleRate", Some(rate)) => return format!("{} kHz", rate / 1000.0),
        ("wordCount" | "polygonCount" | "vertexCount", Some(count)) if count >= 10_000.0 => {
            return format!("{} 万", (count / 1000.0).round() / 10.0);
        }
        _ => {}
    }
    match (key, value.as_str()) {
        ("publishedAt", Some(text)) => {
            if let Some(date) = written_date(text.trim()) {
                return date;
            }
        }
        ("readingDirection", Some("rtl")) => return "从右往左".into(),
        ("readingDirection", Some("ltr")) => return "从左往右".into(),
        _ => {}
    }
    match value {
        Value::Bool(flag) => if *flag { "是" } else { "否" }.to_string(),
        Value::Number(number) => number.to_string(),
        Value::String(text) => {
            let text = text.trim();
            if let Some(language) = is_language(key).then(|| language_name(text)).flatten() {
                return language.to_string();
            }
            if let Some(word) = value_word(key, text) {
                return word.to_string();
            }
            super::files::local_time::format(text).unwrap_or_else(|| text.to_string())
        }
        Value::Array(items) => items
            .iter()
            .map(|item| field_text(key, item))
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("、"),
        Value::Null | Value::Object(_) => String::new(),
    }
}

/// 「2021-04-08」「2021-04」「2021」写成「2021 年 4 月 8 日」；带时刻的和别的写法没有。
fn written_date(text: &str) -> Option<String> {
    let mut words = String::new();
    let mut parts = text.split('-');
    for (unit, most) in [("年", 9999), ("月", 12), ("日", 31)] {
        let Some(part) = parts.next() else {
            break;
        };
        let number = part.parse::<u32>().ok()?;
        if number == 0 || number > most || unit == "年" && part.len() != 4 {
            return None;
        }
        let space = if words.is_empty() { "" } else { " " };
        words.push_str(&format!("{space}{number} {unit}"));
    }
    parts.next().is_none().then_some(words)
}

/// 状态这类固定取值的中文；不认得的为空，照原样显示。
fn value_word(key: &str, value: &str) -> Option<&'static str> {
    Some(match (key, value) {
        ("progressStatus", "inProgress") => "未完成",
        ("progressStatus", "finished") => "已完成",
        ("listeningStatus", "unlistened") => "未收听",
        ("listeningStatus", "listening") => "收听中",
        ("listeningStatus", "listened") => "已听完",
        ("lyricStatus", "local") => "有歌词",
        ("collectedBy", "picker") => "自己选的",
        ("collectedBy", "drop") => "拖进来的",
        ("collectedBy", "webDrop") => "从网页拖的",
        ("collectedBy", "paste") => "粘贴的",
        ("collectedBy", "screenshot") => "截屏",
        ("collectedBy", "download") => "下载的",
        ("collectedBy", "archive") => "从压缩包取的",
        ("collectedBy", "watch") => "盯着的文件夹",
        ("collectedBy", "extension") => "浏览器扩展",
        ("collectedBy", "eagle") => "Eagle",
        _ => return None,
    })
}

fn is_language(key: &str) -> bool {
    matches!(key, "subtitleLanguages" | "audioLanguages" | "language")
}

/// 语言代码的中文名，两字母和三字母的写法都认。认不出时为空。
pub(super) fn language_name(code: &str) -> Option<&'static str> {
    Some(match code.to_ascii_lowercase().as_str() {
        "zh-hans" | "zh-cn" => "简体中文",
        "zh-hant" | "zh-tw" | "zh-hk" => "繁体中文",
        "zh" | "chi" | "zho" => "中文",
        "yue" => "粤语",
        "ja" | "jpn" => "日语",
        "en" | "eng" => "英语",
        "ko" | "kor" => "韩语",
        "fr" | "fre" | "fra" => "法语",
        "de" | "ger" | "deu" => "德语",
        "es" | "spa" => "西班牙语",
        "ru" | "rus" => "俄语",
        _ => return None,
    })
}

/// 分面字段的名字。`shotAt:year` 这样按年、按月归并的字段按原字段叫。
pub(super) fn facet_label(key: &str) -> &str {
    field_label(key.split(':').next().unwrap_or(key))
}

/// 分面取值显示成什么：进度状态、语言和是否写成中文，其余原样。
pub(super) fn facet_value_text(key: &str, value: &str) -> String {
    if let Some(language) = is_language(key).then(|| language_name(value)).flatten() {
        return language.to_string();
    }
    match value {
        "true" => "是",
        "false" => "否",
        _ => value_word(key, value).unwrap_or(value),
    }
    .to_string()
}

/// 元数据键显示成什么。没有收录的键原样返回。
pub(super) fn field_label(key: &str) -> &str {
    match key {
        "extension" => "格式",
        "progressStatus" => "进度",
        "title" => "标题",
        "originalTitle" => "原始标题",
        "seasonTitle" => "季标题",
        "episodeNumber" => "集数",
        "episodeTitle" => "分集标题",
        "episodeCount" => "总集数",
        "airDate" => "放送日期",
        "year" => "年份",
        "resolution" => "分辨率",
        "subtitleLanguages" => "字幕语言",
        "audioLanguages" => "音频语言",
        "fansubGroup" => "字幕组",
        "scanlationGroup" => "汉化组",
        "bangumiId" => "Bangumi ID",
        "watchStatus" => "观看状态",
        "archiveFormat" => "压缩格式",
        "entryCount" => "条目数",
        "totalExpandedSize" => "解压后大小",
        "mainEntry" => "主条目",
        "coverCandidate" => "封面候选",
        "containsExtensions" => "包含的扩展名",
        "contentKinds" => "里面有",
        "previewEntries" => "拼图用的文件",
        "packingNames" => "装箱单",
        "packingDetails" => "装箱单说明",
        "contents" => "内容",
        "hasPassword" => "有密码",
        "splitSet" => "分卷",
        "splitNumber" => "第几卷",
        "checksum" => "校验值",
        "createdAt" => "创建时间",
        "libraryKind" => "资源库类型",
        "manualGroup" => "组",
        "workId" => "作品 ID",
        "rjCode" => "RJ 号",
        "workTitle" => "作品标题",
        "circle" => "社团",
        "creator" => "作者",
        "voiceActors" => "声优",
        "characters" => "角色",
        "series" => "系列",
        "scenarioTags" => "场景标签",
        "audioTraits" => "音频特征",
        "nsfw" => "成人内容",
        "ageRating" => "年龄分级",
        "language" => "语言",
        "releaseDate" => "发售日",
        "price" => "价格",
        "dlCount" => "销量",
        "reviewCount" => "评论数",
        "rateCount" => "评分人数",
        "rateAverage" => "平均评分",
        "rateCountDetail" => "评分分布",
        "rank" => "排名",
        "cover" => "封面",
        "coverSourceWorkId" => "封面来源作品",
        "sourceUrl" => "来源链接",
        "moreSourceUrls" => "别的来源链接",
        "originReferrer" => "来源网页地址",
        "collectedBy" => "怎么收的",
        "collectedAt" => "收进来的时间",
        "purchaseSource" => "购买来源",
        "workRoot" => "作品目录",
        "trackPath" => "音轨路径",
        "trackTitle" => "音轨标题",
        "trackCount" => "音轨数",
        "trackDurationMs" => "音轨时长",
        "durationMs" => "时长",
        "frameCount" => "帧数",
        "lyricStatus" => "歌词状态",
        "listeningStatus" => "收听状态",
        "listeningProgress" => "收听进度",
        "lastListenedAt" => "最近收听",
        "lastOpenedAt" => "最近打开",
        "progressPercent" => "进度",
        "comment" => "注释",
        "note" => "注释",
        "link" => "链接",
        "tagGroups" => "标签",
        "rating" => "评分",
        "addedToLibraryAt" => "添加时间",
        "fileCreatedAt" => "文件创建时间",
        "fileModifiedAt" => "文件修改时间",
        "originTitle" => "来源标题",
        "type" => "类型",
        "favorite" => "收藏",
        "color" => "主色",
        "thumbnailPalette" => "缩略图色板",
        "artist" => "艺术家",
        "album" => "专辑",
        "albumArtist" => "专辑艺术家",
        "trackNumber" => "音轨号",
        "discNumber" => "碟号",
        "genre" => "流派",
        "bitrate" => "比特率",
        "sampleRate" => "采样率",
        "channels" => "声道",
        "codec" => "编码",
        "lyrics" => "歌词",
        "coverArt" => "封面图",
        "musicBrainzId" => "MusicBrainz ID",
        "project" => "项目",
        "tool" => "制作工具",
        "version" => "版本",
        "artboards" => "画板",
        "exportFormats" => "导出格式",
        "linkedAssets" => "链接素材",
        "requiredFonts" => "需要的字体",
        "license" => "许可",
        "updatedAt" => "更新时间",
        "author" => "作者",
        "isbn" => "ISBN",
        "publisher" => "出版社",
        "volumeNumber" => "卷号",
        "pageCount" => "页数",
        "wordCount" => "字数",
        "publishedAt" => "出版日期",
        "readStatus" => "阅读状态",
        "family" => "字族",
        "style" => "样式",
        "weight" => "字重",
        "scripts" => "文字系统",
        "glyphCoverage" => "收字数",
        "foundry" => "字体厂商",
        "variable" => "可变字体",
        "platform" => "平台",
        "region" => "地区",
        "developer" => "开发者",
        "entryPoint" => "启动入口",
        "savePath" => "存档位置",
        "runtimeDependencies" => "运行依赖",
        "playStatus" => "游玩状态",
        "camera" => "相机",
        "lens" => "镜头",
        "shotAt" => "拍摄时间",
        "gps" => "拍摄地点",
        "width" => "宽度",
        "height" => "高度",
        "orientation" => "方向",
        "palette" => "调色板",
        "perceptualHash" => "感知哈希",
        "originalSizeBytes" => "原始大小",
        "chapterNumber" => "章节号",
        "chapterTitle" => "章节标题",
        "readingDirection" => "阅读方向",
        "format" => "格式",
        "polygonCount" => "面数",
        "vertexCount" => "顶点数",
        "dimensions" => "尺寸",
        "materials" => "材质",
        "textures" => "贴图",
        "rigged" => "骨骼绑定",
        "animations" => "动画",
        "unit" => "单位",
        "engineCompatibility" => "引擎兼容",
        "framework" => "框架",
        "packageManager" => "包管理器",
        "readmePath" => "说明文件",
        "entryCommands" => "启动命令",
        "lockfiles" => "锁文件",
        "archived" => "已归档",
        "colorMode" => "颜色模式",
        "draftTitle" => "稿名",
        "draftNumber" => "第几稿",
        "requirement" => "系统要求",
        "engine" => "引擎",
        "languages" => "语言比例",
        "summary" => "简介",
        "launchCount" => "启动次数",
        "lastLaunchedAt" => "上次启动",
        "vendor" => "厂商",
        "architecture" => "架构",
        "installerType" => "安装包类型",
        "dependencies" => "依赖",
        "seasonNumber" => "季",
        "videoCodec" => "视频编码",
        "audioCodec" => "音频编码",
        "container" => "封装格式",
        "providerIds" => "来源 ID",
        "providerCandidates" => "补全候选",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 内置资源库类型声明的字段和排序字段都有中文名。
    #[test]
    fn every_bundled_library_field_has_a_label() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../External/Plugins");
        let mut seen = 0;
        for entry in std::fs::read_dir(root).expect("插件目录").flatten() {
            if !entry.file_name().to_string_lossy().starts_with("library-") {
                continue;
            }
            let text = std::fs::read_to_string(entry.path().join("manifest.json")).expect("清单");
            let manifest: serde_json::Value = serde_json::from_str(&text).expect("清单 JSON");
            let kind = &manifest["contributes"]["libraryKind"];
            for list in ["fields", "sortFields", "facets"] {
                for key in kind[list].as_array().into_iter().flatten() {
                    let key = key.as_str().expect("字段名");
                    let key = key.split(':').next().unwrap_or(key);
                    assert!(
                        field_label(key) != key,
                        "{:?} 的字段 {key} 没有中文名",
                        entry.file_name()
                    );
                    seen += 1;
                }
            }
        }
        assert!(seen > 100);
        assert_eq!(field_label("vendorKey"), "vendorKey");
    }

    /// 带单位的数写成人看的样子，数组用顿号接，没填的是空串。
    #[test]
    fn values_read_like_text() {
        use serde_json::json;
        for (key, value, text) in [
            ("durationMs", json!(245_400), "4:05"),
            ("durationMs", json!("3725000"), "1:02:05"),
            ("bitrate", json!(320), "320 kbps"),
            ("sampleRate", json!(44_100), "44.1 kHz"),
            ("voiceActors", json!(["甲", "", "乙"]), "甲、乙"),
            (
                "audioLanguages",
                json!(["ja", "chi", "ita"]),
                "日语、中文、ita",
            ),
            ("title", json!("en"), "en"),
            ("year", json!(2020), "2020"),
            ("releaseDate", json!("2020-05-01"), "2020-05-01"),
            ("album", json!(null), ""),
            ("wordCount", json!(123_600), "12.4 万"),
            ("wordCount", json!(3_214), "3214"),
            ("polygonCount", json!(1_204_000), "120.4 万"),
            ("publishedAt", json!("2021-04"), "2021 年 4 月"),
        ] {
            assert_eq!(field_text(key, &value), text, "{key} {value}");
        }
        assert_eq!(facet_value_text("subtitleLanguages", "zh-Hans"), "简体中文");
        assert_eq!(facet_value_text("artist", "ja"), "ja");
    }
}
