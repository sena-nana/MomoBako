//! 一条连接：读一个请求，核对和处理放到阻塞线程上，写回答，关掉。读头、读正文、写回答都有时限，正文有上限。

use super::routes::{Answer, METHOD};
use super::server::{self, header, is_local_host, Origin};
use super::{excerpt, log, signing, Shared};
use http_body_util::{BodyExt, Full, LengthLimitError, Limited};
use hyper::body::{Body, Bytes, Incoming};
use hyper::header::{HeaderName, HeaderValue};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{HeaderMap, Method, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use std::convert::Infallible;
use std::pin::pin;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpStream;
use tokio::sync::{Notify, OwnedSemaphorePermit};
use tokio::time::{sleep, timeout};

pub(super) const MAX_BODY: usize = 2 * 1024 * 1024;
/// 一次收发用的缓冲，请求头也不能超过它。
const MAX_BUFFER: usize = 64 * 1024;
/// 测试里短一些，不用真等。
const HEAD_TIMEOUT: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 10 });
const BODY_TIMEOUT: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 15 });
const SEND_TIMEOUT: Duration = Duration::from_secs(15);
const SIGNED_HEADERS: &str =
    "Content-Type, X-Momo-Key, X-Momo-Time, X-Momo-Nonce, X-Momo-Signature";

type Reply = hyper::Response<Full<Bytes>>;

/// 收齐了的一个请求。
pub(super) struct Request {
    pub(super) method: String,
    /// 路径和查询。
    pub(super) target: String,
    pub(super) headers: HeaderMap,
    pub(super) body: Bytes,
}

/// 伺候一条连接到底。一条连接只答一个请求，名额在处理完以后才还。
pub(super) async fn connection(
    shared: Arc<Shared>,
    port: u16,
    stream: TcpStream,
    permit: OwnedSemaphorePermit,
) {
    let permit = Arc::new(permit);
    let answered = Notify::new();
    let service = service_fn(|request| {
        let (shared, permit) = (shared.clone(), permit.clone());
        let answered = &answered;
        async move {
            let reply = handle(shared, port, request, permit).await;
            answered.notify_one();
            Ok::<_, Infallible>(reply)
        }
    });
    let mut served = pin!(http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(HEAD_TIMEOUT)
        .max_buf_size(MAX_BUFFER)
        .keep_alive(false)
        .serve_connection(TokioIo::new(stream), service));
    let stalled = async {
        answered.notified().await;
        sleep(SEND_TIMEOUT).await;
    };
    tokio::select! {
        done = served.as_mut() => match done {
            // 对方半路走了、慢得过了时限，都不是这边的毛病。
            Err(error) if !(error.is_timeout() || error.is_incomplete_message() || error.is_closed()) => log(
                "connectionFailed",
                "外部接口的一条连接出错。",
                serde_json::json!({ "error": error.to_string() }),
            ),
            _ => {}
        },
        () = stalled => log(
            "responseStalled",
            "外部接口的回答一直没被读走，已断开。",
            serde_json::json!({}),
        ),
    }
}

async fn handle(
    shared: Arc<Shared>,
    port: u16,
    request: hyper::Request<Incoming>,
    permit: Arc<OwnedSemaphorePermit>,
) -> Reply {
    let (head, body) = request.into_parts();
    let origin = Origin::of(&head.headers);
    if !is_local_host(&head.headers, port) || matches!(origin, Origin::Refused) {
        let shown = |name| header(&head.headers, name).map(excerpt);
        shared.quiet.refused.log(
            "originRefused",
            "拒绝了一个不是本机程序发来的请求。",
            serde_json::json!({ "host": shown("Host"), "origin": shown("Origin") }),
        );
        let answer = Answer::error(403, "forbidden", "host or origin not allowed", false);
        return reply(answer, None, None);
    }
    if head.method == Method::OPTIONS {
        return preflight(&head.headers, &origin);
    }
    let body = match read(body).await {
        Ok(body) => body,
        Err(answer) => return reply(answer, origin.extension(), None),
    };
    let request = Request {
        method: head.method.to_string(),
        target: head
            .uri
            .path_and_query()
            .map(ToString::to_string)
            .unwrap_or_default(),
        headers: head.headers,
        body,
    };
    let work = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let (answer, key) = server::answer(&shared, port, &request, &origin);
        let nonce = header(&request.headers, signing::NONCE_HEADER).unwrap_or_default();
        let signature = key.map(|key| key.sign_response(port, nonce, answer.status, &answer.body));
        reply(answer, origin.extension(), signature)
    });
    work.await.unwrap_or_else(|error| {
        let answer = Answer::error(500, "internalError", &error.to_string(), false);
        reply(answer, None, None)
    })
}

/// 读正文。写明了超长的一个字节也不读，没写明的读到上限为止。
async fn read(body: Incoming) -> Result<Bytes, Answer> {
    let too_large = || Answer::error(413, "payloadTooLarge", "request body too large", false);
    if body.size_hint().lower() > MAX_BODY as u64 {
        return Err(too_large());
    }
    match timeout(BODY_TIMEOUT, Limited::new(body, MAX_BODY).collect()).await {
        Ok(Ok(body)) => Ok(body.to_bytes()),
        Ok(Err(error)) if error.is::<LengthLimitError>() => Err(too_large()),
        Ok(Err(error)) => Err(Answer::error(
            400,
            "invalidInput",
            &format!("invalid request body: {error}"),
            false,
        )),
        Err(_) => Err(Answer::error(
            408,
            "timeout",
            "request body took too long",
            true,
        )),
    }
}

/// 只对扩展的来源答应预检。答应不等于能用，请求本身仍要签名。
fn preflight(headers: &HeaderMap, origin: &Origin) -> Reply {
    let Some(origin) = origin.extension() else {
        let answer = Answer::error(403, "forbidden", "origin required", false);
        return reply(answer, None, None);
    };
    let answer = Answer {
        status: 204,
        body: Vec::new(),
    };
    let mut reply = reply(answer, Some(origin), None);
    let mut allow = |name, value| {
        reply.headers_mut().insert(
            HeaderName::from_static(name),
            HeaderValue::from_static(value),
        );
    };
    allow("access-control-allow-headers", SIGNED_HEADERS);
    allow("access-control-allow-methods", METHOD);
    if headers.contains_key("Access-Control-Request-Private-Network") {
        allow("access-control-allow-private-network", "true");
    }
    reply
}

/// 拼回答。`origin` 是核对过的扩展来源。
fn reply(answer: Answer, origin: Option<&str>, signature: Option<String>) -> Reply {
    let mut reply = Reply::new(Full::new(answer.body.into()));
    *reply.status_mut() =
        StatusCode::from_u16(answer.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let mut headers = vec![
        ("Content-Type", "application/json"),
        ("Cache-Control", "no-store"),
        ("X-Content-Type-Options", "nosniff"),
    ];
    if let Some(origin) = origin {
        headers.push(("Access-Control-Allow-Origin", origin));
        headers.push(("Access-Control-Expose-Headers", signing::SIGNATURE_HEADER));
        headers.push(("Vary", "Origin"));
    }
    if let Some(signature) = &signature {
        headers.push((signing::SIGNATURE_HEADER, signature));
    }
    for (name, value) in headers {
        // 值都是自己写的或核对过的来源，拼不出头就漏掉这一个，不让整个回答失败。
        match (
            HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_str(value),
        ) {
            (Ok(name), Ok(value)) => {
                reply.headers_mut().insert(name, value);
            }
            _ => log(
                "responseHeaderInvalid",
                "外部接口的回答头写不出来。",
                serde_json::json!({ "name": name }),
            ),
        }
    }
    reply
}
