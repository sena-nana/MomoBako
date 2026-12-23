//! 向 MusicBrainz 发一次搜索，把结果分成拿到应答、连不上和被限流。

use std::{io::Read, time::Duration};

use reqwest::{
    blocking::{Client, Response},
    header::{ACCEPT, RETRY_AFTER},
    StatusCode,
};

/// 只写应用、版本和项目主页，不带任何人的名字和邮箱。
const USER_AGENT: &str = concat!(
    "MomoBako/",
    env!("CARGO_PKG_VERSION"),
    " ( https://github.com/sena-nana/MomoBako )"
);
/// 宿主等一次调用最多 30 秒，这里要早得多就放弃，好分清是连不上还是插件卡死。
const TIMEOUT: Duration = Duration::from_secs(12);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(6);
/// 一页十条录音通常几十 KB。超过这个大小不再读。
const MAX_BODY: u64 = 4 * 1024 * 1024;
const RESULT_LIMIT: &str = "10";

/// 搜索的地址。正式的只有 MusicBrainz，测试才能换成本机的假服务。
pub(crate) struct Endpoint {
    url: String,
    https_only: bool,
}

impl Endpoint {
    pub(crate) fn musicbrainz() -> Self {
        Self {
            url: "https://musicbrainz.org/ws/2/recording".into(),
            https_only: true,
        }
    }

    #[cfg(test)]
    pub(crate) fn local(address: std::net::SocketAddr) -> Self {
        Self {
            url: format!("http://{address}/ws/2/recording"),
            https_only: false,
        }
    }

    fn client(&self) -> reqwest::Result<Client> {
        let client = Client::builder()
            .user_agent(USER_AGENT)
            .timeout(TIMEOUT)
            .connect_timeout(CONNECT_TIMEOUT)
            .https_only(self.https_only);
        // 本机的假服务不能走系统代理。
        let client = if self.https_only {
            client
        } else {
            client.no_proxy()
        };
        client.build()
    }
}

#[derive(Debug)]
pub(crate) enum Fetched {
    Body(Vec<u8>),
    Unreachable(String),
    /// 服务要求等多少秒，没说时是空的。
    Throttled(Option<u64>),
}

/// 发请求。其他状态码、应答太大都是出错；日志写在标准错误，不带查询的内容。
pub(crate) fn fetch(endpoint: &Endpoint, query: &str) -> Result<Fetched, String> {
    let client = endpoint
        .client()
        .map_err(|error| format!("网络组件启动失败：{error}"))?;
    let sent = client
        .get(&endpoint.url)
        .query(&[("query", query), ("fmt", "json"), ("limit", RESULT_LIMIT)])
        .header(ACCEPT, "application/json")
        .send();
    let response = match sent {
        Ok(response) => response,
        Err(error) => return Ok(unreachable(error.without_url().to_string())),
    };
    let status = response.status();
    if matches!(
        status,
        StatusCode::SERVICE_UNAVAILABLE | StatusCode::TOO_MANY_REQUESTS
    ) {
        eprintln!("MusicBrainz throttled the request: {status}");
        return Ok(Fetched::Throttled(retry_after(&response)));
    }
    if !status.is_success() {
        eprintln!("MusicBrainz answered with {status}");
        return Err(format!("MusicBrainz 答复了 {status}"));
    }
    let mut body = Vec::new();
    if let Err(error) = response.take(MAX_BODY + 1).read_to_end(&mut body) {
        return Ok(unreachable(error.to_string()));
    }
    if body.len() as u64 > MAX_BODY {
        eprintln!("MusicBrainz answer is larger than {MAX_BODY} bytes");
        return Err("MusicBrainz 的应答太大，没有读完".into());
    }
    Ok(Fetched::Body(body))
}

fn unreachable(message: String) -> Fetched {
    eprintln!("MusicBrainz could not be reached: {message}");
    Fetched::Unreachable(message)
}

/// `Retry-After` 写的秒数。写成日期的不认，由宿主用默认的时间。
fn retry_after(response: &Response) -> Option<u64> {
    response
        .headers()
        .get(RETRY_AFTER)?
        .to_str()
        .ok()?
        .trim()
        .parse()
        .ok()
}
