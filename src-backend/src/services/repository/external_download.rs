//! 替外部程序下载：大小、时间都有上限，途中随时能停；连哪里、带什么头，每一步跳转都重新核对。

use super::*;
use reqwest::{blocking::Response, header, redirect, Url};
use std::time::Instant;

/// 一件最大多少字节。
const MAX_ASSET_BYTES: u64 = 512 * 1024 * 1024;
/// 一次请求里的各件加起来最大多少字节。
const MAX_BATCH_BYTES: u64 = 2 * 1024 * 1024 * 1024;
/// 这么久一个字节都没来就当下载断了。只要还在动，慢一点没关系。
const STALL_LIMIT: Duration = Duration::from_secs(30);
/// 一次请求里的下载前后最多这么久。
const BATCH_LIMIT: Duration = Duration::from_secs(60 * 60);
/// 途中隔多久问一次还要不要。问一次要读名单，不能每块都问。
const ASK_EVERY: Duration = Duration::from_secs(1);
const CHUNK_BYTES: usize = 64 * 1024;
/// 最多跟着跳几次。
const MAX_REDIRECTS: usize = 10;
/// 外部程序能替自己带上的头，别的不理。不收 `Accept-Encoding`：文件按收到的样子存，压缩过的存下来打不开。
const PASSED_HEADERS: [&str; 6] = [
    "referer",
    "user-agent",
    "cookie",
    "authorization",
    "accept",
    "accept-language",
];

/// 下载的各种上限。
#[derive(Clone, Copy, Debug)]
pub(super) struct DownloadLimits {
    pub(super) asset_bytes: u64,
    pub(super) batch_bytes: u64,
    pub(super) stall: Duration,
    pub(super) total: Duration,
    pub(super) ask_every: Duration,
    pub(super) addresses: AddressRules,
}

impl Default for DownloadLimits {
    fn default() -> Self {
        Self {
            asset_bytes: MAX_ASSET_BYTES,
            batch_bytes: MAX_BATCH_BYTES,
            stall: STALL_LIMIT,
            total: BATCH_LIMIT,
            ask_every: ASK_EVERY,
            addresses: AddressRules::default(),
        }
    }
}

/// 一次请求里的下载，各件共用整批的大小和时间。
pub(super) struct ExternalDownload<'a> {
    limits: DownloadLimits,
    /// 整批还能下多少字节。
    left: u64,
    deadline: Instant,
    /// 还要不要接着下：程序断开了、服务停了就不要。
    wanted: &'a dyn Fn() -> Result<(), ExternalRequestError>,
    asked: Instant,
}

fn failed(message: String) -> ExternalRequestError {
    ExternalRequestError {
        code: "downloadFailed",
        message,
        retryable: true,
    }
}

fn invalid(message: String) -> ExternalRequestError {
    ExternalRequestError {
        code: "invalidInput",
        message,
        retryable: false,
    }
}

/// 外部程序要带的头里能带的那些。写不成头的漏掉。
fn passed_headers(wanted: Option<&BTreeMap<String, String>>) -> header::HeaderMap {
    let mut headers = header::HeaderMap::new();
    for (name, value) in wanted.into_iter().flatten() {
        let name = name.to_ascii_lowercase();
        let name = PASSED_HEADERS.into_iter().find(|passed| *passed == name);
        let value = header::HeaderValue::from_str(value).ok();
        if let Some((name, value)) = name.zip(value) {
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

impl<'a> ExternalDownload<'a> {
    pub(super) fn new(
        limits: DownloadLimits,
        wanted: &'a dyn Fn() -> Result<(), ExternalRequestError>,
    ) -> Self {
        let now = Instant::now();
        Self {
            limits,
            left: limits.batch_bytes,
            deadline: now + limits.total,
            wanted,
            asked: now,
        }
    }

    /// 下载到 `output`，`from` 是在哪里要的。没成的删掉，也不占整批的大小。
    pub(super) fn fetch(
        &mut self,
        url: &str,
        from: AskedFrom<'_>,
        headers: Option<&BTreeMap<String, String>>,
        output: &Path,
    ) -> Result<(), ExternalRequestError> {
        (self.wanted)()?;
        self.asked = Instant::now();
        let result = self.receive(url, from, headers, output);
        match &result {
            Ok(size) => self.left -= size,
            Err(_) => match fs::remove_file(output) {
                Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                    crate::app_log!(
                        "warn",
                        "repository.externalAssets",
                        "partialDownloadNotRemoved",
                        "没下载完的文件删不掉。",
                        serde_json::json!({ "path": output.to_string_lossy(), "error": error.to_string() })
                    );
                }
                _ => {}
            },
        }
        result.map(|_| ())
    }

    /// 按块收，每块之间看时间、大小和还要不要。写明超了的不下，没写明的下到超出为止。
    fn receive(
        &mut self,
        url: &str,
        from: AskedFrom<'_>,
        headers: Option<&BTreeMap<String, String>>,
        output: &Path,
    ) -> Result<u64, ExternalRequestError> {
        let mut response = self.open(url, from, headers)?;
        let status = response.status();
        if !status.is_success() {
            return Err(failed(format!("download returned HTTP {status}")));
        }
        self.check_size(response.content_length().unwrap_or_default())?;
        if let Some(parent) = output.parent() {
            fs::create_dir_all(parent)
                .map_err(io_error)
                .map_err(failed)?;
        }
        let mut file = File::create(output).map_err(io_error).map_err(failed)?;
        let mut chunk = vec![0; CHUNK_BYTES];
        let mut size = 0;
        loop {
            let read = match response.read(&mut chunk) {
                Ok(read) => read,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(failed(format!("download body error: {error}"))),
            };
            if read == 0 {
                return Ok(size);
            }
            size += read as u64;
            self.check_size(size)?;
            file.write_all(&chunk[..read])
                .map_err(io_error)
                .map_err(failed)?;
            self.check_time()?;
            if self.asked.elapsed() >= self.limits.ask_every {
                (self.wanted)()?;
                self.asked = Instant::now();
            }
        }
    }

    /// 发请求，自己跟着跳转走，直到不再跳。
    ///
    /// 不让 HTTP 库去跳：它跳的时候不问地址。每一步先解析、核对，再只连核对过的地址；到过公网以后不再进局域网，局域网的还要看是在哪个网页上要的。
    fn open(
        &self,
        url: &str,
        from: AskedFrom<'_>,
        headers: Option<&BTreeMap<String, String>>,
    ) -> Result<Response, ExternalRequestError> {
        let mut url = Url::parse(url).map_err(|error| invalid(format!("invalid url: {error}")))?;
        let mut headers = passed_headers(headers);
        let mut from_public = false;
        for _ in 0..=MAX_REDIRECTS {
            self.check_time()?;
            let response = self.request(&url, from, &headers, &mut from_public)?;
            let status = response.status();
            let moved = matches!(status.as_u16(), 301 | 302 | 303 | 307 | 308);
            let Some(location) = response.headers().get(header::LOCATION).filter(|_| moved) else {
                return Ok(response);
            };
            let next = location
                .to_str()
                .ok()
                .and_then(|location| url.join(location).ok())
                .ok_or_else(|| failed(format!("HTTP {status} leads to an invalid url")))?;
            if !keeps_headers(&url, &next) {
                headers.clear();
            }
            url = next;
        }
        Err(failed(format!("more than {MAX_REDIRECTS} redirects")))
    }

    /// 核对地址，发一次请求，不跟跳转。
    fn request(
        &self,
        url: &Url,
        from: AskedFrom<'_>,
        headers: &header::HeaderMap,
        from_public: &mut bool,
    ) -> Result<Response, ExternalRequestError> {
        let host = url
            .host_str()
            .filter(|_| matches!(url.scheme(), "http" | "https"))
            .ok_or_else(|| invalid("remoteUrl only supports http and https URLs".to_string()))?;
        let port = url.port_or_known_default().unwrap_or_default();
        let found = resolve(host, port, self.limits.stall)?;
        let route = self.limits.addresses.route(&found, *from_public)?;
        *from_public |= !route.private;
        if route.private {
            from.may_reach_private(host, &self.limits.addresses, self.limits.stall)?;
        }
        if route.addresses.is_empty() {
            crate::app_log!(
                "warn",
                "repository.externalAssets",
                "nameNotResolved",
                "本机解析不到下载地址的主机名，只能由代理去找，连到哪里这边核对不了。",
                serde_json::json!({ "host": host })
            );
        }
        // 阻塞客户端的时限管建立连接到收到回答，之后管每一次读，正好是「多久没动静」。
        let mut client = reqwest::blocking::Client::builder()
            .user_agent("MomoBakoExternalImport/1")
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
            .map_err(|error| failed(format!("download client error: {error}")))?
            .get(url.clone())
            .headers(headers.clone())
            .send()
            // 网址里可能有登录用的东西，不写进原因。
            .map_err(|error| failed(format!("download request failed: {}", error.without_url())))
    }

    fn check_size(&self, size: u64) -> Result<(), ExternalRequestError> {
        let (code, message) = if size > self.limits.asset_bytes {
            let limit = self.limits.asset_bytes;
            (
                "assetTooLarge",
                format!("file is larger than {limit} bytes"),
            )
        } else if size > self.left {
            let limit = self.limits.batch_bytes;
            (
                "batchTooLarge",
                format!("the files of one request are larger than {limit} bytes together"),
            )
        } else {
            return Ok(());
        };
        Err(ExternalRequestError {
            code,
            message,
            retryable: false,
        })
    }

    fn check_time(&self) -> Result<(), ExternalRequestError> {
        if Instant::now() < self.deadline {
            return Ok(());
        }
        Err(ExternalRequestError {
            code: "downloadTimeout",
            message: format!(
                "downloads of one request took longer than {} seconds",
                self.limits.total.as_secs()
            ),
            retryable: true,
        })
    }
}
