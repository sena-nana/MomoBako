//! 核对 `Host`、来源、钥匙、签名、时间和随机数，再按路由表交出去。

use super::clients::{Scope, StoredClient, MAX_APP_NAME};
use super::http::Request;
use super::routes::{allowed, Answer, Call, METHOD, ROUTES};
use super::signing::{self, Key, SignedParts, TIME_WINDOW_MS};
use super::{excerpt, Serving, Shared, LOOPBACK_HOST};
use hyper::HeaderMap;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const PAIR_PATH: &str = "/external/v1/pair";

/// 请求从哪来。
pub(super) enum Origin {
    /// 没有来源：本机程序。
    Native,
    Extension(String),
    /// 网页，或者认不出的。
    Refused,
}

impl Origin {
    pub(super) fn of(headers: &HeaderMap) -> Self {
        if !headers.contains_key("Origin") {
            return Self::Native;
        }
        match header(headers, "Origin") {
            Some(origin) if is_extension(origin) => Self::Extension(origin.to_string()),
            _ => Self::Refused,
        }
    }

    pub(super) fn extension(&self) -> Option<&str> {
        match self {
            Self::Extension(origin) => Some(origin),
            Self::Native | Self::Refused => None,
        }
    }
}

/// 各浏览器扩展的来源：`chrome-extension://`、`moz-extension://`、`safari-web-extension://`。
fn is_extension(origin: &str) -> bool {
    origin.split_once("://").is_some_and(|(scheme, id)| {
        scheme.ends_with("-extension")
            && !id.is_empty()
            && id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    })
}

/// 只出现一次、写得成文字的头。同一个头写两遍时听哪个都不对，当成没有。
pub(super) fn header<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?;
    values.next().is_none().then(|| value.to_str().ok())?
}

/// `Host` 必须就是本机这个端口。别的网站把域名解析到本机来时，这里拦住。
pub(super) fn is_local_host(headers: &HeaderMap, port: u16) -> bool {
    header(headers, "Host").is_some_and(|host| {
        [LOOPBACK_HOST, "localhost"]
            .iter()
            .any(|name| host.eq_ignore_ascii_case(&format!("{name}:{port}")))
    })
}

/// 钥匙是谁的。
enum Holder {
    /// 正开着的配对码。
    Code,
    Client(StoredClient),
    /// 内置调试页。
    Playground,
}

/// 按编号找钥匙。
fn holder(shared: &Shared, key_id: &str) -> Result<Option<(Holder, Key)>, String> {
    if shared.playground.id() == key_id {
        return Ok(Some((Holder::Playground, shared.playground.clone())));
    }
    let book = shared.book.read()?;
    if let Some(code) = book.pairing_key().filter(|code| code.id() == key_id) {
        return Ok(Some((Holder::Code, code)));
    }
    let client = book
        .clients
        .into_iter()
        .find(|client| client.client_id == key_id);
    Ok(client.and_then(|client| {
        let key = client.key()?;
        Some((Holder::Client(client), key))
    }))
}

/// 核对并执行一个请求。钥匙对得上时一并交回，用来给回答签名；对不上的回答不签名。
pub(super) fn answer(
    shared: &Arc<Shared>,
    port: u16,
    request: &Request,
    origin: &Origin,
) -> (Answer, Option<Key>) {
    let (method, target, body) = (
        request.method.as_str(),
        request.target.as_str(),
        request.body.as_ref(),
    );
    let path = target.split(['?', '#']).next().unwrap_or_default();
    let pairing = method == METHOD && path == PAIR_PATH;
    let field = |name| header(&request.headers, name).unwrap_or_default();
    let (key_id, time, nonce, signature) = (
        field(signing::KEY_HEADER),
        field(signing::TIME_HEADER),
        field(signing::NONCE_HEADER),
        field(signing::SIGNATURE_HEADER),
    );
    let parts = SignedParts {
        method,
        target,
        port,
        time,
        nonce,
        body,
    };
    let found = match holder(shared, key_id) {
        // 码只认配对这一条路，拿到别的接口去试和认不出的钥匙一个样。
        Ok(found) => found
            .filter(|(holder, _)| pairing == matches!(holder, Holder::Code))
            .filter(|(_, key)| key.verifies(&parts, signature)),
        Err(error) => {
            // 谁都能引出来，限着记。
            shared.quiet.unreadable.log(
                "clientBookNotRead",
                "外部程序的名单读不出来，它们的请求都没有接。",
                serde_json::json!({ "error": error }),
            );
            let message = "the list of paired clients cannot be read";
            let answer = Answer::refusal(503, "clientsUnreadable", message, true);
            return (answer, None);
        }
    };
    let Some((holder, key)) = found else {
        return (
            Answer::error(401, "unauthorized", "unknown key or wrong signature", false),
            None,
        );
    };
    let answer = checked(shared, &holder, &key, time, nonce, origin)
        .map(|()| match &holder {
            Holder::Code => pair(shared, &key, nonce, origin.extension(), body),
            Holder::Client(client) => {
                call(shared, Some(client), &client.scopes(), method, path, body)
            }
            Holder::Playground => call(shared, None, &[Scope::Collect], method, path, body),
        })
        .unwrap_or_else(|refused| refused);
    (answer, Some(key))
}

/// 签名对了以后还要看时间、随机数和来源。
fn checked(
    shared: &Shared,
    holder: &Holder,
    key: &Key,
    time: &str,
    nonce: &str,
    origin: &Origin,
) -> Result<(), Answer> {
    let refuse = |code, message| Err(Answer::error(401, code, message, false));
    let now = shared.now();
    let in_time = time.parse::<i64>().is_ok_and(|time| {
        // 用过的随机数只在内存里，重启前签的一律不收，免得重启后被重放。拿签了多久和服务开了多久比，
        // 不拿开始的钟点比：时钟往回调以后，新签的请求照样收。毫秒取整差一。
        let running = match shared.serving() {
            Serving::On { since, .. } => since.elapsed().as_millis(),
            Serving::OtherInstance | Serving::Unavailable => 0,
        };
        now.abs_diff(time) <= TIME_WINDOW_MS.unsigned_abs()
            && u128::try_from(now - time).unwrap_or_default() <= running + 1
    });
    if !in_time {
        return refuse("clockSkew", "request time is off");
    }
    let fresh = signing::is_nonce(nonce)
        && shared
            .nonces
            .lock()
            .is_ok_and(|mut nonces| nonces.first_time(&key.id(), nonce));
    if !fresh {
        return refuse("replayed", "nonce missing or already used");
    }
    if let Holder::Client(client) = holder {
        if client.origin.as_deref() != origin.extension() {
            shared.quiet.mismatched.log(
                "originMismatch",
                "一把外部程序的钥匙从别的来源用了，已拒绝。",
                serde_json::json!({
                    "clientId": client.client_id,
                    "origin": origin.extension().map(excerpt),
                }),
            );
            return refuse("originMismatch", "key belongs to another origin");
        }
    }
    Ok(())
}

#[derive(Deserialize)]
struct PairRequest {
    app: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Paired {
    client_id: String,
    salt: String,
    scopes: Vec<Scope>,
}

/// 第一次连：用掉码，绑上来源，记下这个程序。
fn pair(shared: &Shared, code: &Key, nonce: &str, origin: Option<&str>, body: &[u8]) -> Answer {
    let app = serde_json::from_slice::<PairRequest>(body)
        .map(|request| request.app.trim().to_string())
        .unwrap_or_default();
    if app.is_empty() || app.chars().count() > MAX_APP_NAME || app.contains(char::is_control) {
        return Answer::error(400, "invalidInput", "app is required", false);
    }
    match shared.book.pair(code, nonce, &app, origin) {
        Ok(Some((client, salt))) => {
            crate::app_log!(
                "info",
                "runtime.externalApi",
                "clientPaired",
                "一个外部程序配对成功。",
                serde_json::json!({ "clientId": client.client_id, "app": app, "origin": origin })
            );
            shared.announce();
            Answer::json(
                200,
                &Paired {
                    scopes: client.scopes(),
                    client_id: client.client_id,
                    salt,
                },
            )
        }
        Ok(None) => Answer::error(401, "unauthorized", "pairing code already used", false),
        Err(error) => Answer::error(503, "notReady", &error, true),
    }
}

/// 按路由表找到接口，看范围够不够，执行，记下用过。
fn call(
    shared: &Arc<Shared>,
    client: Option<&StoredClient>,
    scopes: &[Scope],
    method: &str,
    path: &str,
    body: &[u8],
) -> Answer {
    let route = ROUTES
        .iter()
        .find(|route| method == METHOD && route.path == path);
    let Some(route) = route else {
        return Answer::error(404, "notFound", "external API route not found", false);
    };
    if !allowed(route, scopes) {
        return Answer::error(
            403,
            "scopeMissing",
            "the key may not call this route",
            false,
        );
    }
    let answer = (route.run)(&Call {
        shared,
        client,
        scopes,
        body,
    });
    if let Some(client) = client {
        shared.note_use(client, 0);
    }
    answer
}
