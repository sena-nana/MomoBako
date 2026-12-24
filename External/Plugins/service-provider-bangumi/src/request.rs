//! 向 Bangumi 要一个条目。日志写在标准错误，不带查询的编号。

use std::{io::Read, time::Duration};

use reqwest::{blocking::Client, header::ACCEPT, StatusCode};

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
            url: "https://api.bgm.tv/v0/subjects".into(),
            https_only: true,
        }
    }

    #[cfg(test)]
    pub(crate) fn local(address: std::net::SocketAddr) -> Self {
        Self {
            url: format!("http://{address}/v0/subjects"),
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

/// 发一次请求，交回应答原文。没查到、连不上、被限流各写一句给用户看的原因。
pub(crate) fn fetch(endpoint: &Endpoint, id: &str) -> Result<Vec<u8>, String> {
    let client = endpoint
        .client()
        .map_err(|error| format!("网络组件启动失败：{error}"))?;
    let response = client
        .get(format!("{}/{id}", endpoint.url))
        .header(ACCEPT, "application/json")
        .send()
        .map_err(|error| unreachable(error.without_url().to_string()))?;
    let status = response.status();
    if !status.is_success() {
        eprintln!("Bangumi answered with {status}");
        return Err(match status {
            StatusCode::NOT_FOUND => "Bangumi 上没有这个编号，或者要登录才能看".into(),
            StatusCode::TOO_MANY_REQUESTS => "Bangumi 现在限制了查询次数，过一会儿再试".into(),
            StatusCode::SERVICE_UNAVAILABLE => "Bangumi 暂时不能用，过一会儿再试".into(),
            _ => format!("Bangumi 答复了 {status}"),
        });
    }
    let mut body = Vec::new();
    response
        .take(MAX_BODY + 1)
        .read_to_end(&mut body)
        .map_err(|error| unreachable(error.to_string()))?;
    if body.len() as u64 > MAX_BODY {
        eprintln!("Bangumi answer is larger than {MAX_BODY} bytes");
        return Err("Bangumi 的应答太大，没有读完".into());
    }
    Ok(body)
}

fn unreachable(message: String) -> String {
    eprintln!("Bangumi could not be reached: {message}");
    format!("连不上 Bangumi：{message}")
}
