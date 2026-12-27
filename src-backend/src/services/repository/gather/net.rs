//! 从网上取一件：只许 http 和 https，大小和时间有上限，不许连到本机和内网。
//!
//! 网址来自网页、剪贴板和别的程序，都不可信。域名由这里自己解析，只连核对过的地址，免得检查时是一个地址、
//! 真正连的时候又换成内网的；每次跳转都从头再查一遍。

use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs},
    time::Instant,
};

use reqwest::{
    blocking::{Client, Response},
    dns::{Addrs, Name, Resolve, Resolving},
    redirect, Url,
};

use super::*;

const MAX_REDIRECTS: usize = 10;
const CHUNK_BYTES: usize = 64 * 1024;
const USER_AGENT: &str = "Mozilla/5.0 (compatible; MomoBako/1)";

/// 下载的各种上限，一次请求里的各件共用总数和总时间。
#[derive(Clone, Copy, Debug)]
pub(in super::super) struct DownloadLimits {
    pub(in super::super) item_bytes: u64,
    pub(in super::super) batch_bytes: u64,
    /// 这么久一个字节都没来就当断了。只要还在动，慢一点没关系。
    pub(in super::super) stall: Duration,
    pub(in super::super) total: Duration,
    pub(super) reach: Reach,
}

/// 这个地址许不许连。
type Reach = fn(IpAddr) -> bool;

impl Default for DownloadLimits {
    fn default() -> Self {
        Self {
            item_bytes: 512 * 1024 * 1024,
            batch_bytes: 2 * 1024 * 1024 * 1024,
            stall: Duration::from_secs(30),
            total: Duration::from_secs(60 * 60),
            // 测试里的网站都开在本机上；要试拦不拦的测试自己写明 `is_public`。
            reach: if cfg!(test) { |_| true } else { is_public },
        }
    }
}

pub(super) struct Request<'r> {
    pub(super) url: &'r str,
    pub(super) headers: &'r BTreeMap<String, String>,
    /// 在哪个网页上看到的。不少网站不带它就不给图。
    pub(super) referrer: Option<&'r str>,
    pub(super) refuse_pages: bool,
}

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
        let mut response = self.open(request)?;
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
            name: file_name(request.url, response.url(), &kind),
            size,
            hash: format!("sha256:{}", hex::encode(hash.finalize())),
        })
    }

    fn open(&self, request: &Request<'_>) -> Result<Response, Failure> {
        let url = Url::parse(request.url.trim())
            .map_err(|_| Failure::new("invalidInput", "这不是一个网址"))?;
        let reach = self.limits.reach;
        check_address(&url, reach)?;
        // 走系统代理时由代理去连，解析也在代理那边；检查还是先在这里做一遍。
        let policy = redirect::Policy::custom(move |attempt| {
            if attempt.previous().len() > MAX_REDIRECTS {
                return attempt.error("跳转太多次");
            }
            match check_address(attempt.url(), reach) {
                Ok(()) => attempt.follow(),
                Err(failure) => attempt.error(Refused(failure)),
            }
        });
        let client = Client::builder()
            .user_agent(USER_AGENT)
            // 阻塞客户端的时限管到收到回答为止，之后管每一次读，正好是「多久没动静」。
            .timeout(self.limits.stall)
            .redirect(policy)
            .dns_resolver(Arc::new(CheckedResolver(reach)))
            .build()
            .map_err(|error| broken(format!("不能下载：{error}")))?;
        let mut builder = client.get(url);
        if let Some(referrer) = request.referrer.filter(|page| is_web_address(page)) {
            builder = builder.header(reqwest::header::REFERER, referrer);
        }
        for (name, value) in request.headers {
            if is_safe_header(name, value) {
                builder = builder.header(name, value);
            }
        }
        let response = builder.send().map_err(refusal)?;
        let status = response.status();
        if status.is_success() {
            Ok(response)
        } else {
            Err(broken(format!("网站没有给：HTTP {}", status.as_u16())))
        }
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

/// 检查没过的，裹成能穿过下载库的错误。
#[derive(Debug)]
struct Refused(Failure);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0.reason)
    }
}

impl std::error::Error for Refused {}

/// 从一层层的错误里找出是不是被这里拦下的。
fn refusal(error: reqwest::Error) -> Failure {
    let mut cause: Option<&(dyn std::error::Error + 'static)> = Some(&error);
    while let Some(current) = cause {
        if let Some(Refused(failure)) = current.downcast_ref::<Refused>() {
            return failure.clone();
        }
        cause = current.source();
    }
    broken(format!("连不上：{}", error.without_url()))
}

/// 域名在这里解析，不许去的地址一个都不交出去。
struct CheckedResolver(Reach);

impl Resolve for CheckedResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let reach = self.0;
        Box::pin(async move {
            let found = allowed_addresses(name.as_str(), reach)
                .map_err(|failure| Box::new(Refused(failure)) as Box<_>)?;
            Ok(Box::new(found.into_iter()) as Addrs)
        })
    }
}

/// 解析一个域名。只要有一个地址不许去就整个不要：正经网站不会一半在内网。
fn allowed_addresses(host: &str, reach: Reach) -> Result<Vec<SocketAddr>, Failure> {
    let found = (host, 0)
        .to_socket_addrs()
        .map_err(|_| broken(format!("找不到 {host}")))?
        .collect::<Vec<_>>();
    if found.is_empty() {
        return Err(broken(format!("找不到 {host}")));
    }
    if found.iter().all(|address| reach(address.ip())) {
        return Ok(found);
    }
    Err(not_allowed())
}

fn not_allowed() -> Failure {
    Failure::new("addressNotAllowed", "这个网址指向本机或内网，不能收")
}

/// 协议和主机都查。写成 IP 的不经过解析，在这里查。
fn check_address(url: &Url, reach: Reach) -> Result<(), Failure> {
    if !matches!(url.scheme(), "http" | "https") {
        return Err(Failure::new("invalidInput", "只能收 http 和 https 的网址"));
    }
    let host = url
        .host_str()
        .ok_or_else(|| Failure::new("invalidInput", "网址里没有域名"))?;
    let literal = host.trim_start_matches('[').trim_end_matches(']');
    match literal.parse::<IpAddr>() {
        Ok(address) if reach(address) => Ok(()),
        Ok(_) => Err(not_allowed()),
        Err(_) => allowed_addresses(host, reach).map(|_| ()),
    }
}

/// 是不是公网上的地址。
///
/// 198.18.0.0/15 是留给测速用的，不拦：不少代理软件给所有域名都解析成这一段，拦了就什么都下载不了。
pub(super) fn is_public(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => is_public_v4(address),
        IpAddr::V6(address) => is_public_v6(address),
    }
}

fn is_public_v4(address: Ipv4Addr) -> bool {
    let [a, b, c, _] = address.octets();
    !(address.is_loopback()
        || address.is_private()
        || address.is_link_local()
        || address.is_multicast()
        || address.is_broadcast()
        || address.is_documentation()
        || a == 0
        // 运营商内部用的。
        || (a == 100 && (64..128).contains(&b))
        || (a, b, c) == (192, 0, 0)
        || a >= 240)
}

fn is_public_v6(address: Ipv6Addr) -> bool {
    let parts = address.segments();
    // 里面包着一个 IPv4 的，按那个 IPv4 算。
    let inner = |high: u16, low: u16| {
        let ([a, b], [c, d]) = (high.to_be_bytes(), low.to_be_bytes());
        is_public_v4(Ipv4Addr::new(a, b, c, d))
    };
    match parts {
        // ::1、::、::a.b.c.d、::ffff:a.b.c.d、::ffff:0:a.b.c.d
        [0, 0, 0, 0, 0, 0 | 0xffff, high, low] | [0, 0, 0, 0, 0xffff, 0, high, low] => {
            inner(high, low)
        }
        // NAT64
        [0x64, 0xff9b, 0, 0, 0, 0, high, low] => inner(high, low),
        [0x64, 0xff9b, ..] => false,
        // 6to4
        [0x2002, high, low, ..] => inner(high, low),
        // Teredo、文档、丢弃用的
        [0x2001, 0 | 0xdb8, ..] | [0x100, 0, 0, 0, ..] => false,
        // 公网单播只有 2000::/3，别的都是本机、内网、组播或没分配的。
        [first, ..] => first & 0xe000 == 0x2000,
    }
}

pub(super) fn is_web_address(url: &str) -> bool {
    let start = url.get(..8).unwrap_or(url).to_ascii_lowercase();
    start.starts_with("http://") || start.starts_with("https://")
}

/// 主机名不许自己写：那样看着是在找这个网站，实际问的是另一个。
fn is_safe_header(name: &str, value: &str) -> bool {
    !name.is_empty()
        && !name.eq_ignore_ascii_case("host")
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        && !value.contains(['\r', '\n'])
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
    fn only_public_addresses_are_allowed() {
        for refused in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "224.0.0.1",
            "255.255.255.255",
            "192.0.2.1",
            "240.0.0.1",
            "::",
            "::1",
            "::ffff:127.0.0.1",
            "::ffff:192.168.0.1",
            "::127.0.0.1",
            "64:ff9b::a00:1",
            "64:ff9b:1::1",
            "2002:7f00:1::",
            "2001:db8::1",
            "2001::1",
            "fc00::1",
            "fe80::1",
            "ff02::1",
            "100::1",
        ] {
            assert!(!is_public(refused.parse().expect(refused)), "{refused}");
        }
        for allowed in [
            "1.1.1.1",
            "93.184.216.34",
            "198.18.0.7",
            "2606:4700::1111",
            "::ffff:1.1.1.1",
            "64:ff9b::101:101",
            "2002:101:101::",
        ] {
            assert!(is_public(allowed.parse().expect(allowed)), "{allowed}");
        }
    }

    /// 同一个地址的各种写法，网址解析以后都认得出来。
    #[test]
    fn odd_spellings_of_local_addresses_are_refused() {
        for url in [
            "http://localhost/a",
            "http://127.1/a",
            "http://2130706433/a",
            "http://0x7f.0.0.1/a",
            "http://0177.0.0.1/a",
            "http://[::1]/a",
            "http://[::ffff:7f00:1]/a",
            "http://a@127.0.0.1/",
        ] {
            let failure = check_address(&Url::parse(url).expect(url), is_public).expect_err(url);
            assert_eq!(failure.code, "addressNotAllowed", "{url}");
        }
        for url in ["file:///etc/passwd", "ftp://1.1.1.1/a", "data:text/plain,a"] {
            let failure = check_address(&Url::parse(url).expect(url), is_public).expect_err(url);
            assert_eq!(failure.code, "invalidInput", "{url}");
        }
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
