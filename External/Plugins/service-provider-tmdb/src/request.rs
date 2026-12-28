//! 向 TMDB 要一份 JSON。日志写在标准错误，不带密钥和查询的内容。

use std::{
    collections::VecDeque,
    io::Read,
    sync::{Mutex, PoisonError},
    time::{Duration, Instant},
};

use reqwest::{
    blocking::{Client, Response},
    header::{ACCEPT, RETRY_AFTER},
    redirect::Policy,
    StatusCode,
};
use serde::de::DeserializeOwned;

/// 只写应用、版本和项目主页，不带任何人的名字和邮箱。
const USER_AGENT: &str = concat!(
    "MomoBako/",
    env!("CARGO_PKG_VERSION"),
    " ( https://github.com/sena-nana/MomoBako )"
);
/// 查一个文件一共最多这么久。宿主等一次调用最多 30 秒，要早得多就放弃，好分清是连不上还是插件卡死。
const BUDGET: Duration = Duration::from_secs(22);
const TIMEOUT: Duration = Duration::from_secs(10);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(6);
/// 一季的集目录带简介和演职员，长的有几百 KB。超过这个大小不再读。
const MAX_BODY: u64 = 8 * 1024 * 1024;
/// 界面语言是中文，没有译名的条目 TMDB 会给原名。
const LANGUAGE: &str = "zh-CN";
/// 一季的几十集一个个查时，搜索和集目录是同一份：留最近几份，过几分钟就不用了。
const KEEP: usize = 16;
const KEEP_FOR: Duration = Duration::from_secs(5 * 60);

/// 为什么没拿到应答。
#[derive(Debug, PartialEq)]
pub(crate) enum Trouble {
    Unreachable(String),
    /// 服务要求等多少秒，没说时是空的。
    Throttled(Option<u64>),
    /// 给用户看的原因。
    Failed(String),
}

/// 服务的地址。正式的只有 TMDB，测试才能换成本机的假服务。
pub(crate) struct Endpoint {
    url: String,
    https_only: bool,
}

impl Endpoint {
    pub(crate) fn tmdb() -> Self {
        Self {
            url: "https://api.themoviedb.org/3".into(),
            https_only: true,
        }
    }

    #[cfg(test)]
    pub(crate) fn local(address: std::net::SocketAddr) -> Self {
        Self {
            url: format!("http://{address}/3"),
            https_only: false,
        }
    }

    fn client(&self) -> reqwest::Result<Client> {
        let client = Client::builder()
            .user_agent(USER_AGENT)
            .connect_timeout(CONNECT_TIMEOUT)
            // 短密钥写在网址里，不能随跳转带到别处；接口正常时也不跳转。
            .redirect(Policy::none())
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

/// 用户自己申请的密钥。TMDB 给两种，都能用：短的写在网址里，长的写在请求头里。
pub(crate) enum Key {
    Short(String),
    Token(String),
}

impl Key {
    pub(crate) fn read(text: &str) -> Result<Self, String> {
        let text = text.trim();
        if text.is_empty() {
            return Err("还没有填 TMDB 密钥。到设置的「插件管理」里打开 TMDB 填上再查".into());
        }
        if !text.bytes().all(|byte| byte.is_ascii_graphic()) {
            return Err("TMDB 密钥里有空格或别的字符，重新复制一遍再填".into());
        }
        Ok(if text.contains('.') {
            Self::Token(text.into())
        } else {
            Self::Short(text.into())
        })
    }
}

/// 查一个文件用的连接，管着这一次总共能花多久。
pub(crate) struct Service {
    endpoint: Endpoint,
    key: Key,
    client: Client,
    until: Instant,
}

impl Service {
    pub(crate) fn new(endpoint: Endpoint, key: Key) -> Result<Self, String> {
        let client = endpoint
            .client()
            .map_err(|error| format!("网络组件启动失败：{error}"))?;
        Ok(Self {
            endpoint,
            key,
            client,
            until: Instant::now() + BUDGET,
        })
    }

    /// 要一份应答并读成 `T`。TMDB 上没有这一条时是空的。
    pub(crate) fn get<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<Option<T>, Trouble> {
        let name = format!("{}{path}?{query:?}", self.endpoint.url);
        let body = match recent(&name) {
            Some(body) => body,
            None => {
                let Some(body) = self.fetch(path, query)? else {
                    return Ok(None);
                };
                remember(name, &body);
                body
            }
        };
        serde_json::from_slice(&body).map(Some).map_err(|error| {
            eprintln!("TMDB answer could not be parsed: {error}");
            Trouble::Failed("TMDB 的应答读不懂".into())
        })
    }

    fn fetch(&self, path: &str, query: &[(&str, &str)]) -> Result<Option<Vec<u8>>, Trouble> {
        let left = self.until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(unreachable("等太久了".into()));
        }
        let request = self
            .client
            .get(format!("{}{path}", self.endpoint.url))
            .timeout(left.min(TIMEOUT))
            .query(&[("language", LANGUAGE)])
            .query(query)
            .header(ACCEPT, "application/json");
        let request = match &self.key {
            Key::Short(key) => request.query(&[("api_key", key)]),
            Key::Token(token) => request.bearer_auth(token),
        };
        // 网址里有密钥，出错时不能带出来。
        let response = request
            .send()
            .map_err(|error| unreachable(error.without_url().to_string()))?;
        let status = response.status();
        if !status.is_success() {
            eprintln!("TMDB answered with {status}");
            return match status {
                StatusCode::NOT_FOUND => Ok(None),
                StatusCode::TOO_MANY_REQUESTS | StatusCode::SERVICE_UNAVAILABLE => {
                    Err(Trouble::Throttled(retry_after(&response)))
                }
                StatusCode::UNAUTHORIZED => Err(Trouble::Failed(
                    "TMDB 不认这个密钥。到设置的「插件管理」里打开 TMDB 核对一下".into(),
                )),
                _ => Err(Trouble::Failed(format!("TMDB 答复了 {status}"))),
            };
        }
        let mut body = Vec::new();
        response
            .take(MAX_BODY + 1)
            .read_to_end(&mut body)
            .map_err(|error| unreachable(error.to_string()))?;
        if body.len() as u64 > MAX_BODY {
            eprintln!("TMDB answer is larger than {MAX_BODY} bytes");
            return Err(Trouble::Failed("TMDB 的应答太大，没有读完".into()));
        }
        Ok(Some(body))
    }
}

fn unreachable(message: String) -> Trouble {
    eprintln!("TMDB could not be reached: {message}");
    Trouble::Unreachable(message)
}

/// `Retry-After` 写的秒数。写成日期的不认，由宿主用默认的时间。
fn retry_after(response: &Response) -> Option<u64> {
    let value = response.headers().get(RETRY_AFTER)?;
    value.to_str().ok()?.trim().parse().ok()
}

/// 刚要过的应答，新的在后面。名字里没有密钥。
static RECENT: Mutex<VecDeque<(Instant, String, Vec<u8>)>> = Mutex::new(VecDeque::new());

fn recent(name: &str) -> Option<Vec<u8>> {
    let mut kept = RECENT.lock().unwrap_or_else(PoisonError::into_inner);
    kept.retain(|(at, _, _)| at.elapsed() < KEEP_FOR);
    let found = kept.iter().find(|(_, kept, _)| kept == name);
    found.map(|(_, _, body)| body.clone())
}

fn remember(name: String, body: &[u8]) {
    let mut kept = RECENT.lock().unwrap_or_else(PoisonError::into_inner);
    if kept.len() == KEEP {
        kept.pop_front();
    }
    kept.push_back((Instant::now(), name, body.to_vec()));
}
