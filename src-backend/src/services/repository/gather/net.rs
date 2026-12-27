//! 从网上取一件：只许 http 和 https，大小和时间有上限；连哪里、带什么头，每一步跳转都重新核对（[`address`]）。
//!
//! 网址来自网页、剪贴板和别的程序，都不可信。

use std::time::Instant;

use reqwest::{
    blocking::{Client, Response},
    header::{self, HeaderMap, HeaderValue},
    redirect, Url,
};

use super::address::{resolve, AddressRules, AskedFrom};
use super::*;

const MAX_REDIRECTS: usize = 10;
const CHUNK_BYTES: usize = 64 * 1024;
const USER_AGENT: &str = "Mozilla/5.0 (compatible; MomoBako/1)";
/// 能替来源带上的头，别的不理。不收 `Accept-Encoding`：文件按收到的样子存，压缩过的存下来打不开。
const PASSED_HEADERS: [&str; 6] = [
    "referer",
    "user-agent",
    "cookie",
    "authorization",
    "accept",
    "accept-language",
];

/// 下载的各种上限，一次请求里的各件共用总数和总时间。
#[derive(Clone, Copy, Debug)]
pub(in super::super) struct DownloadLimits {
    pub(in super::super) item_bytes: u64,
    pub(in super::super) batch_bytes: u64,
    /// 这么久一个字节都没来就当断了。只要还在动，慢一点没关系。
    pub(in super::super) stall: Duration,
    pub(in super::super) total: Duration,
    pub(in super::super) addresses: AddressRules,
}

impl Default for DownloadLimits {
    fn default() -> Self {
        Self {
            item_bytes: 512 * 1024 * 1024,
            batch_bytes: 2 * 1024 * 1024 * 1024,
            stall: Duration::from_secs(30),
            total: Duration::from_secs(60 * 60),
            addresses: AddressRules::default(),
        }
    }
}

pub(super) struct Request<'r> {
    pub(super) url: &'r str,
    pub(super) headers: &'r BTreeMap<String, String>,
    pub(super) from: &'r AskedFrom,
    pub(super) refuse_pages: bool,
}

#[derive(Debug)]
pub(super) struct Received {
    pub(super) name: String,
    pub(super) size: u64,
    pub(super) hash: String,
}

/// 一次请求里的下载。
pub(super) struct Download<'d> {
    limits: DownloadLimits,
    cancellation: &'d dyn CancellationCheck,
    left: u64,
    deadline: Instant,
}

impl<'d> Download<'d> {
    pub(super) fn new(limits: DownloadLimits, cancellation: &'d dyn CancellationCheck) -> Self {
        Self {
            limits,
            cancellation,
            left: limits.batch_bytes,
            deadline: Instant::now() + limits.total,
        }
    }

    /// 下载到 `output`，边下边算哈希，落盘了才算好。没成的删掉，也不占总数。
    pub(super) fn fetch(
        &mut self,
        request: &Request<'_>,
        output: &Path,
        moved: &dyn Fn(u64, Option<u64>),
    ) -> Result<Received, Failure> {
        let result = self.receive(request, output, moved);
        match &result {
            Ok(received) => self.left -= received.size,
            Err(_) if output.exists() => {
                if let Err(error) = fs::remove_file(output) {
                    log(
                        "warn",
                        "partialDownloadLeft",
                        "没下载完的文件删不掉。",
                        serde_json::json!({ "error": error.to_string() }),
                    );
                }
            }
            Err(_) => {}
        }
        result
    }

    fn receive(
        &self,
        request: &Request<'_>,
        output: &Path,
        moved: &dyn Fn(u64, Option<u64>),
    ) -> Result<Received, Failure> {
        self.check_time()?;
        let (mut response, landed) = self.open(request)?;
        let kind = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.split(';').next())
            .map(|value| value.trim().to_ascii_lowercase())
            .unwrap_or_default();
        if request.refuse_pages && kind == "text/html" {
            return Err(Failure::new("notAFile", "这个网址是一个网页，不是文件"));
        }
        let total = response.content_length();
        self.check_size(total.unwrap_or_default())?;
        let mut file = File::create_new(output).map_err(io_error)?;
        let mut hash = Sha256::new();
        let mut size = 0_u64;
        let mut chunk = vec![0; CHUNK_BYTES];
        loop {
            self.cancellation.checkpoint()?;
            self.check_time()?;
            let read = match response.read(&mut chunk) {
                Ok(0) => break,
                Ok(read) => read,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(broken(format!("下载断了：{error}"))),
            };
            size += read as u64;
            self.check_size(size)?;
            hash.update(&chunk[..read]);
            file.write_all(&chunk[..read]).map_err(io_error)?;
            moved(size, total);
        }
        file.sync_all().map_err(io_error)?;
        Ok(Received {
            name: file_name(request.url, &landed, &kind),
            size,
            hash: format!("sha256:{}", hex::encode(hash.finalize())),
        })
    }

    /// 发请求，自己跟着跳转走，直到不再跳。交回回答和最后停在哪。
    ///
    /// 不让 HTTP 库去跳：它跳的时候不问地址。每一步先解析、核对，再只连核对过的地址；到过公网以后不再进局域网，
    /// 局域网的还要看是在哪个网页上要的。
    fn open(&self, request: &Request<'_>) -> Result<(Response, Url), Failure> {
        let mut url = Url::parse(request.url.trim())
            .map_err(|_| Failure::new("invalidInput", "这不是一个网址"))?;
        let mut headers = passed_headers(request.headers);
        let mut from_public = false;
        for _ in 0..=MAX_REDIRECTS {
            self.cancellation.checkpoint()?;
            self.check_time()?;
            let response = self.send(&url, request.from, &headers, &mut from_public)?;
            let status = response.status();
            let moved = matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308);
            let Some(location) = response.headers().get(header::LOCATION).filter(|_| moved) else {
                return match status.is_success() {
                    true => Ok((response, url)),
                    false => Err(broken(format!("网站没有给：HTTP {}", status.as_u16()))),
                };
            };
            let next = location
                .to_str()
                .ok()
                .and_then(|location| url.join(location).ok())
                .ok_or_else(|| broken("网站跳转到一个不像网址的地方".to_string()))?;
            if !keeps_headers(&url, &next) {
                headers.clear();
            }
            url = next;
        }
        Err(broken("跳转太多次".to_string()))
    }

    /// 核对地址，发一次请求，不跟跳转。
    fn send(
        &self,
        url: &Url,
        from: &AskedFrom,
        headers: &HeaderMap,
        from_public: &mut bool,
    ) -> Result<Response, Failure> {
        let host = url
            .host_str()
            .filter(|_| matches!(url.scheme(), "http" | "https"))
            .ok_or_else(|| Failure::new("invalidInput", "只能收 http 和 https 的网址"))?;
        let rules = &self.limits.addresses;
        let port = url.port_or_known_default().unwrap_or_default();
        let found = resolve(host, port, self.limits.stall)?;
        let route = rules.route(&found, *from_public)?;
        *from_public |= !route.private;
        if route.private {
            from.may_reach_private(host, rules)?;
        }
        if route.addresses.is_empty() {
            log(
                "warn",
                "nameNotResolved",
                "本机解析不到下载地址的主机名，只能由代理去找，连到哪里这边核对不了。",
                serde_json::json!({ "host": host }),
            );
        }
        let mut client = Client::builder()
            .user_agent(USER_AGENT)
            // 阻塞客户端的时限管到收到回答为止，之后管每一次读，正好是「多久没动静」。
            .timeout(self.limits.stall)
            .redirect(redirect::Policy::none())
            // 只连刚才核对过的地址。没有地址的直连不通，只能走代理。
            .resolve_to_addrs(host, &route.addresses);
        if route.private {
            // 局域网的地址不交给代理：代理在哪、它替我们连到哪都不知道。
            client = client.no_proxy();
        }
        client
            .build()
            .map_err(|error| broken(format!("不能下载：{error}")))?
            .get(url.clone())
            .headers(headers.clone())
            .send()
            // 网址里可能有登录用的东西，不写进原因。
            .map_err(|error| broken(format!("连不上：{}", error.without_url())))
    }

    fn check_size(&self, size: u64) -> Result<(), Failure> {
        if size > self.limits.item_bytes {
            let limit = format_size_label(self.limits.item_bytes as i64);
            return Err(Failure::new(
                "assetTooLarge",
                format!("太大了，一件最多 {limit}"),
            ));
        }
        if size > self.left {
            let limit = format_size_label(self.limits.batch_bytes as i64);
            return Err(Failure::new(
                "batchTooLarge",
                format!("一次最多下载 {limit}"),
            ));
        }
        Ok(())
    }

    fn check_time(&self) -> Result<(), Failure> {
        if Instant::now() < self.deadline {
            return Ok(());
        }
        Err(Failure::passing("downloadTimeout", "下载太久了，先停下来"))
    }
}

fn broken(reason: String) -> Failure {
    Failure::passing("downloadFailed", reason)
}

/// 来源要带的头里能带的那些。写不成头的漏掉。
fn passed_headers(wanted: &BTreeMap<String, String>) -> HeaderMap {
    let mut headers = HeaderMap::new();
    for (name, value) in wanted {
        let name = name.to_ascii_lowercase();
        let name = PASSED_HEADERS.into_iter().find(|passed| *passed == name);
        if let Some((name, value)) = name.zip(HeaderValue::from_str(value).ok()) {
            headers.insert(name, value);
        }
    }
    headers
}

/// 跳到 `to` 以后还能不能带着原来的头：同一个主机和端口才行，只多放行从 http 换到 https。
fn keeps_headers(from: &Url, to: &Url) -> bool {
    let place = |url: &Url| (url.scheme().to_string(), url.port_or_known_default());
    let same = place(from) == place(to);
    let secured = place(from) == ("http".to_string(), Some(80))
        && place(to) == ("https".to_string(), Some(443));
    from.host_str() == to.host_str() && (same || secured)
}

/// 在网页 `page` 上看到的 `url`，告诉网站是从哪来的：同一个网站说完整的网址，别的网站只说是哪个网站，从 https 到
/// http 什么也不说。和浏览器平时的做法一样。
pub(super) fn referrer(page: &str, url: &str) -> Option<String> {
    let page = Url::parse(page).ok()?;
    let url = Url::parse(url.trim()).ok()?;
    let is_web = |url: &Url| matches!(url.scheme(), "http" | "https");
    if !is_web(&page) || !is_web(&url) || (page.scheme(), url.scheme()) == ("https", "http") {
        return None;
    }
    match page.origin() == url.origin() {
        true => Some(origin::plain_address(page.as_str())),
        false => Some(format!("{}/", page.origin().ascii_serialization())),
    }
}

pub(super) fn is_web_address(url: &str) -> bool {
    let start = url.get(..8).unwrap_or(url).to_ascii_lowercase();
    start.starts_with("http://") || start.starts_with("https://")
}

/// 图片的类型各能用哪些扩展名，第一个是要补的那个。类型说得很死，扩展名不在里面就是写错了。
const PICTURES: [(&str, &[&str]); 11] = [
    ("image/jpeg", &["jpg", "jpeg", "jpe", "jfif", "mpo"]),
    ("image/png", &["png", "apng"]),
    ("image/apng", &["png", "apng"]),
    ("image/gif", &["gif"]),
    ("image/webp", &["webp"]),
    ("image/avif", &["avif", "avifs"]),
    ("image/heic", &["heic", "heif", "hif"]),
    ("image/jxl", &["jxl"]),
    ("image/svg+xml", &["svg", "svgz"]),
    ("image/bmp", &["bmp", "dib"]),
    ("image/x-ms-bmp", &["bmp", "dib"]),
];

/// 很多格式共用的壳：`.docx`、`.cbz` 都是 zip，相机原片多半是 tiff，`.ai` 也说是 pdf。名字里写的比类型准，
/// 只在没有扩展名、或者扩展名其实是网页脚本时才补。
const SHELLS: [(&str, &str); 14] = [
    ("application/zip", "zip"),
    ("application/x-zip-compressed", "zip"),
    ("application/gzip", "gz"),
    ("application/pdf", "pdf"),
    ("application/xml", "xml"),
    ("text/xml", "xml"),
    ("image/tiff", "tiff"),
    ("video/mp4", "mp4"),
    ("video/webm", "webm"),
    ("video/quicktime", "mov"),
    ("audio/mpeg", "mp3"),
    ("audio/flac", "flac"),
    ("audio/ogg", "ogg"),
    ("audio/wav", "wav"),
];

/// 网页脚本的扩展名，说的是网站怎么给的，不是文件是什么。
const SCRIPTS: [&str; 13] = [
    "php", "asp", "aspx", "ashx", "axd", "jsp", "jspx", "do", "action", "cgi", "cfm", "htm", "html",
];

/// 按原来的网址起名，没有扩展名时看跳转后的。再按 [`PICTURES`] 和 [`SHELLS`] 看要不要在后面补一个。
/// 网站没说类型、说的不认得时照名字的来。
fn file_name(asked: &str, landed: &Url, kind: &str) -> String {
    let has_extension = |name: &String| Path::new(name).extension().is_some();
    let asked = naming::name_from_url(asked);
    let landed = naming::name_from_url(landed.as_str());
    let named = [&asked, &landed].into_iter().flatten();
    let name = named
        .clone()
        .find(|name| has_extension(name))
        .or(named.clone().next())
        .map_or("网上的文件", String::as_str);
    let extension = Path::new(name)
        .extension()
        .map(|extension| extension.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let picture = PICTURES.iter().find(|(known, _)| *known == kind);
    let shell = SHELLS.iter().find(|(known, _)| *known == kind);
    let missing = match (picture, shell) {
        (Some((_, fitting)), _) if !fitting.contains(&extension.as_str()) => Some(fitting[0]),
        (_, Some((_, usual))) if extension.is_empty() || SCRIPTS.contains(&extension.as_str()) => {
            Some(*usual)
        }
        _ => None,
    };
    missing.map_or_else(|| name.to_string(), |missing| format!("{name}.{missing}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_site_learns_only_what_a_browser_would_tell() {
        let page = "https://me:pw@a.test/album?id=1#2";
        for (url, told) in [
            ("https://a.test/1.png", Some("https://a.test/album?id=1")),
            (
                "https://a.test:443/1.png",
                Some("https://a.test/album?id=1"),
            ),
            ("https://img.a.test/1.png", Some("https://a.test/")),
            ("https://a.test:8443/1.png", Some("https://a.test/")),
            ("http://a.test/1.png", None),
        ] {
            assert_eq!(referrer(page, url).as_deref(), told, "{url}");
        }
        let upgraded = referrer("http://a.test:8080/x", "https://a.test/1.png");
        assert_eq!(upgraded.as_deref(), Some("http://a.test:8080/"));
        assert_eq!(referrer("file:///a.html", "https://a.test/"), None);
    }

    #[test]
    fn a_download_is_named_after_its_address_or_type() {
        let landed = Url::parse("https://cdn.test/x/photo.webp?w=1").expect("url");
        let name = |asked: &str, kind: &str| file_name(asked, &landed, kind);
        assert_eq!(name("https://a.test/%E7%8C%AB.png?x=1", ""), "猫.png");
        assert_eq!(name("https://a.test/image", "image/webp"), "photo.webp");
        assert_eq!(name("https://a.test/get.php", "image/png"), "get.php.png");
        assert_eq!(name("https://a.test/a.JPEG", "image/jpeg"), "a.JPEG");
        assert_eq!(name("https://a.test/a.jpg", "image/webp"), "a.jpg.webp");
        assert_eq!(name("https://a.test/a.bin", "application/x"), "a.bin");
        for (right, kind) in [
            ("书.docx", "application/zip"),
            ("a.kmz", "application/zip"),
            ("a.nef", "image/tiff"),
            ("a.m4a", "video/mp4"),
            ("a.3gp", "video/mp4"),
            ("a.rss", "application/xml"),
            ("a.ai", "application/pdf"),
            ("a.mkv", "video/webm"),
        ] {
            assert_eq!(name(&format!("https://a.test/{right}"), kind), right);
        }
        assert_eq!(
            name("https://a.test/get.aspx", "application/zip"),
            "get.aspx.zip"
        );
        let plain = Url::parse("https://a.test/image").expect("url");
        assert_eq!(
            file_name("https://a.test/image", &plain, "image/png"),
            "image.png"
        );
        let bare = Url::parse("https://a.test/").expect("url");
        assert_eq!(
            file_name("https://a.test/", &bare, "image/gif"),
            "网上的文件.gif"
        );
    }
}
