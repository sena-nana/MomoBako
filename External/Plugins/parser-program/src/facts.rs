//! 从一个文件里读出来的情况，以及换成元数据字段。

use image::RgbaImage;
use momobako_mutsuki_plugin_sdk::candidates::put_text;
use serde_json::{json, Map, Value};

use crate::naming;
use crate::text::{one_line, short};

pub const WINDOWS: &str = "Windows";
pub const MACOS: &str = "macOS";
pub const LINUX: &str = "Linux";
pub const ANDROID: &str = "Android";

pub const BITS_64: &str = "64 位";
pub const BITS_32: &str = "32 位";
pub const ARM64: &str = "ARM64";
pub const ARM: &str = "ARM";
pub const ANY: &str = "通用";

pub const PORTABLE: &str = "便携版";

/// 各格式读得到什么就填什么，读不到的空着。
#[derive(Clone, Debug, Default)]
pub struct Facts {
    pub title: Option<String>,
    pub vendor: Option<String>,
    pub version: Option<String>,
    pub platform: Option<&'static str>,
    pub architecture: Option<&'static str>,
    pub installer: Option<&'static str>,
    pub requirement: Option<String>,
    pub released: Option<String>,
    pub signer: Option<String>,
    pub region: Option<&'static str>,
    pub license: Option<String>,
    pub homepage: Option<String>,
    /// 只在要画图时才读。
    pub icon: Option<RgbaImage>,
    /// 是游戏机的文件，不是装在电脑上的软件。
    pub game: bool,
}

impl Facts {
    /// 文件里没写的从文件名补。标题里的版本号和「安装包」在这里拿掉。
    pub fn finish(mut self, stem: &str) -> Self {
        let named = naming::read_name(stem);
        let version = self.version.as_deref().and_then(naming::version);
        // 有的把 8.6.9 在程序里写成 8.69：数字一样时信分得更细的那个。
        let digits = |text: &str| text.replace('.', "");
        let finer = named.version.clone().filter(|name| {
            let own = version.as_deref().unwrap_or_default();
            digits(name) == digits(own) && name.matches('.').count() > own.matches('.').count()
        });
        self.version = finer.or(version).or(named.version);
        let title = self.title.map(|title| one_line(&title));
        let title = title.filter(|title| !title.is_empty());
        self.title = Some(match title {
            Some(title) if self.game => title,
            Some(title) => naming::product(&title, self.version.as_deref()),
            None => named.title,
        });
        self.platform = self.platform.or(named.platform);
        self.architecture = self.architecture.or(named.architecture);
        self
    }

    /// 元数据字段。游戏的出品方写在 `developer`，软件的写在 `vendor`。
    pub fn fields(&self) -> Map<String, Value> {
        let mut fields = Map::new();
        let vendor = if self.game { "developer" } else { "vendor" };
        let texts = [
            ("title", self.title.as_deref()),
            (vendor, self.vendor.as_deref()),
            ("version", self.version.as_deref()),
            ("platform", self.platform),
            ("architecture", self.architecture),
            ("installerType", self.installer),
            ("requirement", self.requirement.as_deref()),
            ("releaseDate", self.released.as_deref()),
            ("region", self.region),
            ("license", self.license.as_deref()),
            ("sourceUrl", self.homepage.as_deref()),
        ];
        for (key, value) in texts {
            put_text(&mut fields, key, &short(value.unwrap_or_default(), 200));
        }
        if self.game {
            fields.insert("libraryKind".into(), json!("game"));
        }
        fields
    }
}

/// Unix 秒写成日期。1990 年以前和未来的多半是编译器填的假数，不要。
pub fn date(seconds: i64) -> Option<String> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(i64::MAX, |now| now.as_secs() as i64);
    if !(631_152_000..=now.saturating_add(86_400)).contains(&seconds) {
        return None;
    }
    utc(seconds).get(..10).map(String::from)
}

/// Unix 秒写成 UTC 的 RFC 3339。
pub fn utc(seconds: i64) -> String {
    let (day, second) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
    // 按公历算年月日：从 0000-03-01 数起，400 年一轮。
    let shifted = day.saturating_add(719_468);
    let era = shifted.div_euclid(146_097);
    let of_era = shifted.rem_euclid(146_097);
    let year = (of_era - of_era / 1_460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year + year / 4 - year / 100);
    let month = (5 * of_year + 2) / 153;
    let date = of_year - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    let year = year + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{date:02}T{:02}:{:02}:{:02}Z",
        second / 3600,
        second / 60 % 60,
        second % 60
    )
}

/// Windows 的 100 纳秒计数（从 1601 年起）换成 Unix 秒。
pub fn from_file_time(ticks: u64) -> i64 {
    (ticks / 10_000_000) as i64 - 11_644_473_600
}
