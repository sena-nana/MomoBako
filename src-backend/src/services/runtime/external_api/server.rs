//! 接请求：抢到服务权和端口，核对 `Host`、来源、钥匙、签名、时间和随机数，再按路由表交出去。

use super::clients::{Scope, StoredClient};
use super::routes::{allowed, Answer, Call, METHOD, ROUTES};
use super::signing::{self, Key, SignedParts, TIME_WINDOW_MS};
use super::{log, now_unix_millis, Shared, LOOPBACK_HOST};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::Read;
use std::ops::RangeInclusive;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;
use tiny_http::{Header, Method, Request, Response, Server};

const SERVE_LOCK_FILE: &str = "external-api.lock";
/// 没抢到服务权或端口时隔多久再试。
const RETRY: Duration = Duration::from_secs(3);
/// 没有请求时多久醒一次，看要不要停、码有没有过期。
const TICK: Duration = Duration::from_millis(500);
const MAX_BODY: u64 = 2 * 1024 * 1024;
const MAX_APP_NAME: usize = 40;
const PAIR_PATH: &str = "/external/v1/pair";
const SIGNED_HEADERS: &str =
    "Content-Type, X-Momo-Key, X-Momo-Time, X-Momo-Nonce, X-Momo-Signature";

/// 听着的服务。服务锁跟着它，放掉时松开。
struct Listening {
    server: Server,
    port: u16,
    _claim: File,
}

/// 先抢一次服务权和端口，再起服务线程：正常启动时，返回以后端口就已经定了。
pub(super) fn spawn(
    shared: Arc<Shared>,
    stop: Arc<AtomicBool>,
    ports: RangeInclusive<u16>,
) -> Result<(), String> {
    let first = listen(&shared, &ports).unwrap_or_else(|error| {
        log(
            "listenFailed",
            "外部接口暂时听不了端口，会接着试。",
            serde_json::json!({ "error": error }),
        );
        None
    });
    thread::Builder::new()
        .name("external-api".to_string())
        .spawn(move || run(&shared, &stop, &ports, first))
        .map(drop)
        .map_err(|error| format!("外部接口线程起不来：{error}"))
}

/// 没听上就隔一会儿再抢，听上了就服务到被叫停。
///
/// 同一个服务目录只有一个进程听端口，文件锁随进程退出自动松开，别的进程接着上。
fn run(
    shared: &Arc<Shared>,
    stop: &AtomicBool,
    ports: &RangeInclusive<u16>,
    mut listening: Option<Listening>,
) {
    while !stop.load(Ordering::Acquire) {
        if let Some(Listening { server, port, .. }) = &listening {
            serve(shared, stop, server, *port);
            shared.port.store(0, Ordering::Release);
            return;
        }
        let mut waited = Duration::ZERO;
        while waited < RETRY && !stop.load(Ordering::Acquire) {
            thread::sleep(TICK);
            watch_code(shared);
            waited += TICK;
        }
        // 第一次失败已经记过日志，之后每次重试的同一个错误不再记。
        listening = listen(shared, ports).unwrap_or_default();
    }
}

/// 抢服务权、听端口，听上了就告诉界面。
fn listen(shared: &Shared, ports: &RangeInclusive<u16>) -> Result<Option<Listening>, String> {
    let listening = claim(shared, ports)?;
    if let Some(Listening { port, .. }) = &listening {
        shared.since.store(now_unix_millis(), Ordering::Release);
        shared.port.store(*port, Ordering::Release);
        shared.announce();
    }
    Ok(listening)
}

/// 拿到服务权并听上第一个空着的端口；服务权在别的进程手里时返回 `None`。
fn claim(shared: &Shared, ports: &RangeInclusive<u16>) -> Result<Option<Listening>, String> {
    let claim = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(shared.root.join(SERVE_LOCK_FILE))
        .map_err(|error| format!("服务锁打不开：{error}"))?;
    match claim.try_lock() {
        Ok(()) => {}
        Err(std::fs::TryLockError::WouldBlock) => return Ok(None),
        Err(std::fs::TryLockError::Error(error)) => return Err(format!("服务锁拿不到：{error}")),
    }
    let mut last = String::new();
    for port in ports.clone() {
        match Server::http((LOOPBACK_HOST, port)) {
            Ok(server) => {
                let port = server
                    .server_addr()
                    .to_ip()
                    .map(|address| address.port())
                    .ok_or("听的不是 TCP 端口")?;
                return Ok(Some(Listening {
                    server,
                    port,
                    _claim: claim,
                }));
            }
            Err(error) => last = error.to_string(),
        }
    }
    Err(format!(
        "端口 {}–{} 都用不了：{last}",
        ports.start(),
        ports.end()
    ))
}

/// 这个进程出的码没了（用掉、过期、试错太多）要让界面收起来，不管是不是这个进程在听端口。
fn watch_code(shared: &Shared) {
    if !shared.code_open.load(Ordering::Acquire) {
        return;
    }
    match shared.book.read() {
        Ok(book) if book.open_code().is_none() => {
            shared.code_open.store(false, Ordering::Release);
            shared.announce();
        }
        Ok(_) => {}
        Err(error) => log(
            "pairingCodeNotRead",
            "配对码的状态读不出来。",
            serde_json::json!({ "error": error }),
        ),
    }
}

fn serve(shared: &Arc<Shared>, stop: &AtomicBool, server: &Server, port: u16) {
    while !stop.load(Ordering::Acquire) {
        match server.recv_timeout(TICK) {
            Ok(Some(request)) => {
                let shared = shared.clone();
                thread::spawn(move || handle(&shared, port, request));
            }
            Ok(None) => {}
            Err(error) => log(
                "receiveFailed",
                "外部接口接请求失败。",
                serde_json::json!({ "error": error.to_string() }),
            ),
        }
        watch_code(shared);
    }
}

/// 请求从哪来。
enum Origin {
    /// 没有来源：本机程序。
    Native,
    Extension(String),
    /// 网页，或者认不出的。
    Refused,
}

impl Origin {
    fn of(request: &Request) -> Self {
        match header(request, "Origin") {
            None => Self::Native,
            Some(origin) if is_extension(&origin) => Self::Extension(origin),
            Some(_) => Self::Refused,
        }
    }

    fn extension(&self) -> Option<&str> {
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

fn header(request: &Request, name: &str) -> Option<String> {
    request
        .headers()
        .iter()
        .find(|header| header.field.as_str().as_str().eq_ignore_ascii_case(name))
        .map(|header| header.value.as_str().trim().to_string())
}

/// `Host` 必须就是本机这个端口。别的网站把域名解析到本机来时，这里拦住。
fn is_local_host(request: &Request, port: u16) -> bool {
    header(request, "Host").is_some_and(|host| {
        [LOOPBACK_HOST, "localhost"]
            .iter()
            .any(|name| host.eq_ignore_ascii_case(&format!("{name}:{port}")))
    })
}

fn handle(shared: &Shared, port: u16, mut request: Request) {
    let origin = Origin::of(&request);
    if !is_local_host(&request, port) || matches!(origin, Origin::Refused) {
        log(
            "originRefused",
            "拒绝了一个不是本机程序发来的请求。",
            serde_json::json!({ "host": header(&request, "Host"), "origin": header(&request, "Origin") }),
        );
        let answer = Answer::error(403, "forbidden", "host or origin not allowed", false);
        return respond(request, None, answer, Vec::new());
    }
    if request.method() == &Method::Options {
        return preflight(request, origin.extension());
    }
    let mut body = Vec::new();
    let read = request
        .as_reader()
        .take(MAX_BODY + 1)
        .read_to_end(&mut body);
    let (answer, signature) = match read {
        Err(error) => (
            Answer::error(
                400,
                "invalidInput",
                &format!("invalid request body: {error}"),
                false,
            ),
            None,
        ),
        Ok(_) if body.len() as u64 > MAX_BODY => (
            Answer::error(413, "payloadTooLarge", "request body too large", false),
            None,
        ),
        Ok(_) => {
            let (answer, key) = answer(shared, port, &request, &origin, &body);
            let nonce = header(&request, signing::NONCE_HEADER).unwrap_or_default();
            let signature =
                key.map(|key| key.sign_response(port, &nonce, answer.status, &answer.body));
            (answer, signature)
        }
    };
    let extra = signature.map(|value| (signing::SIGNATURE_HEADER, value));
    respond(
        request,
        origin.extension(),
        answer,
        extra.into_iter().collect(),
    );
}

/// 只对扩展的来源答应预检。答应不等于能用，请求本身仍要签名。
fn preflight(request: Request, origin: Option<&str>) {
    if origin.is_none() {
        let answer = Answer::error(403, "forbidden", "origin required", false);
        return respond(request, None, answer, Vec::new());
    }
    let mut headers = vec![
        ("Access-Control-Allow-Headers", SIGNED_HEADERS.to_string()),
        ("Access-Control-Allow-Methods", METHOD.to_string()),
    ];
    if header(&request, "Access-Control-Request-Private-Network").is_some() {
        headers.push(("Access-Control-Allow-Private-Network", "true".to_string()));
    }
    let answer = Answer {
        status: 204,
        body: Vec::new(),
        collected: 0,
    };
    respond(request, origin, answer, headers);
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
    if let Some(code) = book.open_code().filter(|code| code.id() == key_id) {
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
fn answer(
    shared: &Shared,
    port: u16,
    request: &Request,
    origin: &Origin,
    body: &[u8],
) -> (Answer, Option<Key>) {
    let target = request.url();
    let path = target.split(['?', '#']).next().unwrap_or_default();
    let method = request.method().as_str();
    let pairing = method == METHOD && path == PAIR_PATH;
    let field = |name| header(request, name).unwrap_or_default();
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
        time: &time,
        nonce: &nonce,
        body,
    };
    let found = match holder(shared, &key_id) {
        // 码只认配对这一条路，拿到别的接口去试和认不出的钥匙一个样。
        Ok(found) => found
            .filter(|(holder, _)| pairing == matches!(holder, Holder::Code))
            .filter(|(_, key)| key.verifies(&parts, &signature)),
        Err(error) => return (Answer::error(503, "notReady", &error, true), None),
    };
    let Some((holder, key)) = found else {
        if pairing {
            note_wrong_code(shared);
        }
        return (
            Answer::error(401, "unauthorized", "unknown key or wrong signature", false),
            None,
        );
    };
    let answer = checked(shared, &holder, &key, &time, &nonce, origin)
        .map(|()| match &holder {
            Holder::Code => pair(shared, &key, &nonce, origin.extension(), body),
            Holder::Client(client) => {
                call(shared, Some(client), &client.scopes, method, path, body)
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
    let now = now_unix_millis();
    let in_time = time.parse::<i64>().is_ok_and(|time| {
        // 用过的随机数只在内存里，重启前签的一律不收，免得重启后被重放。
        time >= shared.since.load(Ordering::Acquire)
            && now.abs_diff(time) <= TIME_WINDOW_MS.unsigned_abs()
    });
    if !in_time {
        return refuse("clockSkew", "request time is off");
    }
    let fresh = signing::is_nonce(nonce)
        && shared
            .nonces
            .lock()
            .is_ok_and(|mut nonces| nonces.first_time(&key.id(), nonce, now));
    if !fresh {
        return refuse("replayed", "nonce missing or already used");
    }
    if let Holder::Client(client) = holder {
        if client.origin.as_deref() != origin.extension() {
            log(
                "originMismatch",
                "一把外部程序的钥匙从别的来源用了，已拒绝。",
                serde_json::json!({ "clientId": client.client_id, "origin": origin.extension() }),
            );
            return refuse("originMismatch", "key belongs to another origin");
        }
    }
    Ok(())
}

fn note_wrong_code(shared: &Shared) {
    match shared.book.note_wrong_code() {
        Ok(false) => {}
        Ok(true) => {
            log(
                "pairingCodeSpent",
                "配对码试错太多次，已作废。",
                serde_json::json!({}),
            );
            shared.announce();
        }
        Err(error) => log(
            "pairingAttemptNotRecorded",
            "配对码试错没有记下来。",
            serde_json::json!({ "error": error }),
        ),
    }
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
                    client_id: client.client_id,
                    salt,
                    scopes: client.scopes,
                },
            )
        }
        Ok(None) => Answer::error(401, "unauthorized", "pairing code already used", false),
        Err(error) => Answer::error(503, "notReady", &error, true),
    }
}

/// 按路由表找到接口，看范围够不够，执行，记下用过。
fn call(
    shared: &Shared,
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
        match shared.book.note_use(client, answer.collected) {
            Ok(true) => shared.announce(),
            Ok(false) => {}
            Err(error) => log(
                "useNotRecorded",
                "外部程序的使用时间没有记下来。",
                serde_json::json!({ "clientId": client.client_id, "error": error }),
            ),
        }
    }
    answer
}

fn respond(
    request: Request,
    origin: Option<&str>,
    answer: Answer,
    extra: Vec<(&'static str, String)>,
) {
    let mut response = Response::from_data(answer.body).with_status_code(answer.status);
    let mut headers = vec![
        ("Content-Type", "application/json".to_string()),
        ("Cache-Control", "no-store".to_string()),
        ("X-Content-Type-Options", "nosniff".to_string()),
    ];
    if let Some(origin) = origin {
        headers.push(("Access-Control-Allow-Origin", origin.to_string()));
        headers.push((
            "Access-Control-Expose-Headers",
            signing::SIGNATURE_HEADER.to_string(),
        ));
        headers.push(("Vary", "Origin".to_string()));
    }
    headers.extend(extra);
    for (name, value) in headers {
        // 值都是自己写的或核对过的来源，拼不出头就漏掉这一个，不让整个回答失败。
        match Header::from_bytes(name.as_bytes(), value.as_bytes()) {
            Ok(header) => response.add_header(header),
            Err(()) => log(
                "responseHeaderInvalid",
                "外部接口的回答头写不出来。",
                serde_json::json!({ "name": name }),
            ),
        }
    }
    if let Err(error) = request.respond(response) {
        log(
            "responseSendFailed",
            "外部接口的回答没有发出去。",
            serde_json::json!({ "error": error.to_string() }),
        );
    }
}
