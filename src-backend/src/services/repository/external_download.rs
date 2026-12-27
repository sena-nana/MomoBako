//! 替外部程序下载：大小、时间都有上限，途中随时能停。

use super::*;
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

/// 下载的各种上限。
#[derive(Clone, Copy, Debug)]
pub(super) struct DownloadLimits {
    pub(super) asset_bytes: u64,
    pub(super) batch_bytes: u64,
    pub(super) stall: Duration,
    pub(super) total: Duration,
    pub(super) ask_every: Duration,
}

impl Default for DownloadLimits {
    fn default() -> Self {
        Self {
            asset_bytes: MAX_ASSET_BYTES,
            batch_bytes: MAX_BATCH_BYTES,
            stall: STALL_LIMIT,
            total: BATCH_LIMIT,
            ask_every: ASK_EVERY,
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

    /// 下载到 `output`。没成的删掉，也不占整批的大小。
    pub(super) fn fetch(
        &mut self,
        url: &str,
        headers: Option<&BTreeMap<String, String>>,
        output: &Path,
    ) -> Result<(), ExternalRequestError> {
        (self.wanted)()?;
        self.asked = Instant::now();
        let result = self.receive(url, headers, output);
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
        headers: Option<&BTreeMap<String, String>>,
        output: &Path,
    ) -> Result<u64, ExternalRequestError> {
        self.check_time()?;
        // 阻塞客户端的时限管建立连接到收到回答，之后管每一次读，正好是「多久没动静」。
        let client = reqwest::blocking::Client::builder()
            .user_agent("MomoBakoExternalImport/1")
            .timeout(self.limits.stall)
            .build()
            .map_err(|error| failed(format!("download client error: {error}")))?;
        let mut request = client.get(url);
        for (name, value) in headers.into_iter().flatten() {
            if is_safe_external_header_name(name) && !value.contains(['\r', '\n']) {
                request = request.header(name, value);
            }
        }
        let mut response = request
            .send()
            .map_err(|error| failed(format!("download request failed: {error}")))?;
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

pub(super) fn is_safe_external_header_name(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-'))
}
