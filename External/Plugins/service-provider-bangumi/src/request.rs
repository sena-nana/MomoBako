//! 向 Bangumi 要一个条目，或者搜条目。日志写在标准错误，不带查询的内容。

use std::{io::Read, time::Duration};

use reqwest::{
    blocking::{Client, RequestBuilder},
    header::{ACCEPT, CONTENT_TYPE, RETRY_AFTER},
    StatusCode,
};
use serde_json::json;

/// 搜一次要几条。同名的几季、剧场版和特别篇都会排进来，要得比给用户的多。
const SEARCH_LIMIT: &str = "20";
/// 条目类型：动画。
pub(crate) const ANIME: u64 = 2;

/// 只写应用、版本和项目主页，不带任何人的名字和邮箱。
const USER_AGENT: &str = concat!(
    "MomoBako/",
    env!("CARGO_PKG_VERSION"),
    " ( https://github.com/sena-nana/MomoBako )"
);
/// 宿主等一次调用最多 30 秒，这里要早得多就放弃，好分清是连不上还是插件卡死。
const TIMEOUT: Duration = Duration::from_secs(12);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(6);
/// 一个条目通常几十 KB。超过这个大小不再读。
const MAX_BODY: u64 = 4 * 1024 * 1024;

/// 条目的地址。正式的只有 Bangumi，测试才能换成本机的假服务。
pub(crate) struct Endpoint {
    url: String,
    https_only: bool,
}

impl Endpoint {
    pub(crate) fn bangumi() -> Self {
        Self {
            url: "https://api.bgm.tv/v0".into(),
            https_only: true,
        }
    }

    #[cfg(test)]
    pub(crate) fn local(address: std::net::SocketAddr) -> Self {
        Self {
            url: format!("http://{address}/v0"),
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

/// 为什么没拿到应答。
#[derive(Debug)]
pub(crate) enum Trouble {
    Unreachable(String),
    /// 服务要求等多少秒，没说时是空的。
    Throttled(Option<u64>),
    /// 给用户看的原因。
    Failed(String),
}

impl Trouble {
    /// 按编号查时写给用户看的一句。
    pub(crate) fn told(self) -> String {
        match self {
            Self::Unreachable(message) => format!("连不上 Bangumi：{message}"),
            Self::Throttled(_) => "Bangumi 现在不让查，过一会儿再试".into(),
            Self::Failed(message) => message,
        }
    }
}

/// 要一个条目，交回应答原文。
pub(crate) fn subject(endpoint: &Endpoint, id: &str) -> Result<Vec<u8>, Trouble> {
    let client = client(endpoint)?;
    send(client.get(format!("{}/subjects/{id}", endpoint.url)))
}

/// 按名字搜动画，最像的在前。
pub(crate) fn search(endpoint: &Endpoint, keyword: &str) -> Result<Vec<u8>, Trouble> {
    let asked = json!({ "keyword": keyword, "sort": "match", "filter": { "type": [ANIME] } });
    let request = client(endpoint)?
        .post(format!("{}/search/subjects", endpoint.url))
        .query(&[("limit", SEARCH_LIMIT)])
        .header(CONTENT_TYPE, "application/json")
        .body(asked.to_string());
    send(request)
}

fn client(endpoint: &Endpoint) -> Result<Client, Trouble> {
    endpoint
        .client()
        .map_err(|error| Trouble::Failed(format!("网络组件启动失败：{error}")))
}

fn send(request: RequestBuilder) -> Result<Vec<u8>, Trouble> {
    let response = request
        .header(ACCEPT, "application/json")
        .send()
        .map_err(|error| unreachable(error.without_url().to_string()))?;
    let status = response.status();
    if !status.is_success() {
        eprintln!("Bangumi answered with {status}");
        return Err(match status {
            StatusCode::NOT_FOUND => {
                Trouble::Failed("Bangumi 上没有这个编号，或者要登录才能看".into())
            }
            StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE => {
                // 写成日期的不认，由宿主用默认的时间。
                let wait = response.headers().get(RETRY_AFTER);
                let wait = wait.and_then(|wait| wait.to_str().ok()?.trim().parse().ok());
                Trouble::Throttled(wait)
            }
            _ => Trouble::Failed(format!("Bangumi 答复了 {status}")),
        });
    }
    let mut body = Vec::new();
    response
        .take(MAX_BODY + 1)
        .read_to_end(&mut body)
        .map_err(|error| unreachable(error.to_string()))?;
    if body.len() as u64 > MAX_BODY {
        eprintln!("Bangumi answer is larger than {MAX_BODY} bytes");
        return Err(Trouble::Failed("Bangumi 的应答太大，没有读完".into()));
    }
    Ok(body)
}

fn unreachable(message: String) -> Trouble {
    eprintln!("Bangumi could not be reached: {message}");
    Trouble::Unreachable(message)
}
