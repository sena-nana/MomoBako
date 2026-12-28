//! 外部接口的安全测试：真的起服务，用裸 TCP 发请求，头由测试说了算。

use super::signing::{self, Key, SignedParts};
use super::*;
use crate::services::repository::test_support::{
    create_local_repository_record_for_external_tests, create_test_state,
};
use serde_json::{json, Value};
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

mod collect;
mod robust;

const EXTENSION: &str = "chrome-extension://abcdefghijklmnopabcdefghijklmnop";
const HEALTH: &str = "/external/v1/health";
const LIST: &str = "/external/v1/repositories:list";
const ADD: &str = "/external/v1/assets:add";
const RESULT: &str = "/external/v1/assets:result";
const PAIR: &str = "/external/v1/pair";

struct Fixture {
    api: Option<ExternalApi>,
    state: Arc<RepositoryState>,
    root: PathBuf,
    repo_id: String,
}

/// 收到的回答：状态、头（小写名字）、正文。
struct Reply {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Reply {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(field, _)| field == &name.to_ascii_lowercase())
            .map(|(_, value)| value.as_str())
    }

    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).expect("JSON body")
    }

    fn code(&self) -> String {
        self.json()["code"].as_str().unwrap_or_default().to_string()
    }
}

/// 一次请求，默认是扩展好好签过名的样子，测试再把某一处弄坏。
struct Sent<'a> {
    key: &'a Key,
    method: &'a str,
    path: &'a str,
    origin: Option<&'a str>,
    body: String,
    /// 签名时盖住的正文，和发出去的不同就是被改过。
    signed_body: Option<String>,
    signed_port: Option<u16>,
    host: Option<String>,
    time: i64,
    nonce: String,
}

impl<'a> Sent<'a> {
    fn new(key: &'a Key, path: &'a str) -> Self {
        Self {
            key,
            method: "POST",
            path,
            origin: Some(EXTENSION),
            body: "{}".to_string(),
            signed_body: None,
            signed_port: None,
            host: None,
            time: now_unix_millis(),
            nonce: signing::nonce().expect("nonce"),
        }
    }
}

impl Fixture {
    fn new(name: &str) -> Self {
        let (state, root, repo_root, _) = create_test_state(name);
        let repo_id = create_local_repository_record_for_external_tests(&state, &repo_root);
        let mut fixture = Self {
            api: None,
            state: Arc::new(state),
            root,
            repo_id,
        };
        fixture.restart();
        fixture
    }

    fn start(&self) -> ExternalApi {
        ExternalApi::start(&self.root, self.state.clone(), Arc::default(), 0..=0)
            .expect("external API should start")
    }

    /// 关掉再开，和退出程序再打开一样，端口多半也换了。
    fn restart(&mut self) {
        self.api = None;
        let api = self.start();
        wait_for_port(&api);
        self.api = Some(api);
    }

    fn api(&self) -> &ExternalApi {
        self.api.as_ref().expect("running API")
    }

    fn port(&self) -> u16 {
        self.api().port().expect("listening port")
    }

    /// 界面上出一串码，返回它的钥匙。
    fn code(&self) -> Key {
        self.api().begin_pairing().expect("pairing code");
        self.api()
            .shared
            .book
            .read()
            .expect("book")
            .open_code()
            .expect("open code")
    }

    fn try_pair(&self, code: &Key, origin: Option<&str>) -> (Reply, Option<Key>) {
        let sent = Sent {
            origin,
            body: json!({ "app": "Chrome" }).to_string(),
            ..Sent::new(code, PAIR)
        };
        let nonce = sent.nonce.clone();
        let reply = self.send(sent);
        let key = (reply.status == 200)
            .then(|| code.lasting(&nonce, reply.json()["salt"].as_str().expect("salt")));
        (reply, key)
    }

    fn pair(&self) -> Key {
        let (reply, key) = self.try_pair(&self.code(), Some(EXTENSION));
        assert_eq!(reply.status, 200);
        key.expect("lasting key")
    }

    fn send(&self, sent: Sent<'_>) -> Reply {
        let port = self.port();
        let time = sent.time.to_string();
        let signature = sent.key.sign_request(&SignedParts {
            method: sent.method,
            target: sent.path,
            port: sent.signed_port.unwrap_or(port),
            time: &time,
            nonce: &sent.nonce,
            body: sent.signed_body.as_ref().unwrap_or(&sent.body).as_bytes(),
        });
        let mut head = format!(
            "{} {} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nContent-Length: {}\r\n\
             X-Momo-Key: {}\r\nX-Momo-Time: {time}\r\nX-Momo-Nonce: {}\r\nX-Momo-Signature: {signature}\r\n",
            sent.method,
            sent.path,
            sent.host.unwrap_or_else(|| format!("127.0.0.1:{port}")),
            sent.body.len(),
            sent.key.id(),
            sent.nonce,
        );
        if let Some(origin) = sent.origin {
            head.push_str(&format!("Origin: {origin}\r\n"));
        }
        raw(port, &format!("{head}\r\n{}", sent.body))
    }

    /// 收一件东西的请求正文。
    fn wanted(&self, id: Option<&str>, url: &str, filename: &str) -> String {
        json!({
            "requestId": id,
            "repoId": self.repo_id,
            "client": { "id": "someone-else", "name": "自称".repeat(500) },
            "items": [{
                "kind": "remoteUrl",
                "pageUrl": url,
                "url": url,
                "filename": filename,
                "metadata": { "sourceUrl": url },
            }],
        })
        .to_string()
    }

    /// 界面问不到时直接看登记处：断开以后钥匙不能再问。
    fn outcome(&self, id: &str) -> Option<Value> {
        self.api().shared.collections.outcome(id)
    }

    fn ask(&self, key: &Key, id: &str) -> Reply {
        self.send(Sent {
            body: json!({ "requestId": id }).to_string(),
            ..Sent::new(key, RESULT)
        })
    }

    fn status(&self, key: &Key) -> u16 {
        self.send(Sent::new(key, LIST)).status
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.api = None;
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn wait_until<T>(mut ready: impl FnMut() -> Option<T>) -> T {
    let started = Instant::now();
    loop {
        if let Some(found) = ready() {
            return found;
        }
        assert!(started.elapsed() < Duration::from_secs(15), "not in time");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn wait_for_port(api: &ExternalApi) {
    let started = Instant::now();
    while api.port().is_none() {
        assert!(
            started.elapsed() < Duration::from_secs(15),
            "no port in time"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn raw(port: u16, request: &str) -> Reply {
    let mut stream = TcpStream::connect((LOOPBACK_HOST, port)).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("read timeout");
    stream.write_all(request.as_bytes()).expect("send");
    let mut reply = Vec::new();
    stream.read_to_end(&mut reply).expect("read");
    let split = reply
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .expect("end of head");
    let head = String::from_utf8_lossy(&reply[..split]).into_owned();
    let mut lines = head.split("\r\n");
    let status = lines
        .next()
        .and_then(|line| line.split(' ').nth(1))
        .and_then(|status| status.parse().ok())
        .expect("status");
    Reply {
        status,
        headers: lines
            .filter_map(|line| line.split_once(':'))
            .map(|(name, value)| (name.to_ascii_lowercase(), value.trim().to_string()))
            .collect(),
        body: reply[split + 4..].to_vec(),
    }
}

/// 配一次，重启后接着用；回答的签名能核对出是同一个 MomoBako。
#[test]
fn a_paired_extension_survives_a_restart() {
    let mut fixture = Fixture::new("external-restart");
    let key = fixture.pair();
    for _ in 0..2 {
        let sent = Sent::new(&key, HEALTH);
        let nonce = sent.nonce.clone();
        let reply = fixture.send(sent);
        assert_eq!(reply.status, 200);
        assert_eq!(
            reply.header(signing::SIGNATURE_HEADER),
            Some(key.sign_response(fixture.port(), &nonce, 200, &reply.body)).as_deref()
        );
        assert_eq!(reply.json()["scopes"], json!(["collect"]));
        assert_eq!(reply.header("access-control-allow-origin"), Some(EXTENSION));
        fixture.restart();
    }
    let list = fixture.send(Sent::new(&key, LIST)).json();
    assert_eq!(list[0]["repoId"], fixture.repo_id.as_str());
    assert_eq!(
        list[0].as_object().expect("repository").len(),
        2,
        "只告诉编号和名字"
    );
    let clients = fixture.api().clients().expect("clients");
    assert!(clients.code.is_none());
    assert_eq!(clients.clients[0].app, "Chrome");
    assert!(clients.clients[0].browser_extension);
    assert!(clients.clients[0].last_used_at.is_some());
}

#[test]
fn a_wrong_or_revoked_key_is_refused() {
    let fixture = Fixture::new("external-revoked");
    let stranger = fixture.send(Sent::new(&Key::random().expect("key"), LIST));
    assert_eq!(stranger.status, 401);
    assert!(stranger.header(signing::SIGNATURE_HEADER).is_none());
    // 编号对、钥匙错。
    let key = fixture.pair();
    let port = fixture.port();
    let forged = raw(
        port,
        &format!(
            "POST {LIST} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nContent-Length: 0\r\n\
             X-Momo-Key: {}\r\nX-Momo-Time: {}\r\nX-Momo-Nonce: {}\r\nX-Momo-Signature: {}\r\n\r\n",
            key.id(),
            now_unix_millis(),
            signing::nonce().expect("nonce"),
            "0".repeat(64)
        ),
    );
    assert_eq!(forged.status, 401);
    assert_eq!(fixture.status(&key), 200);
    fixture.api().disconnect(&key.id()).expect("disconnect");
    assert_eq!(fixture.status(&key), 401);
    assert!(fixture.api().disconnect(&key.id()).is_err());
}

#[test]
fn a_key_is_bound_to_the_origin_it_was_paired_from() {
    let fixture = Fixture::new("external-origin");
    let key = fixture.pair();
    for origin in [
        Some("chrome-extension://ponmlkjihgfedcbaponmlkjihgfedcba"),
        Some("moz-extension://abcdefghijklmnopabcdefghijklmnop"),
        None,
    ] {
        let reply = fixture.send(Sent {
            origin,
            ..Sent::new(&key, LIST)
        });
        assert_eq!(
            (reply.status, reply.code().as_str()),
            (401, "originMismatch")
        );
    }
    // 本机程序没有来源，它的钥匙给了扩展也不能用。
    let (reply, native) = fixture.try_pair(&fixture.code(), None);
    assert_eq!(reply.status, 200);
    let native = native.expect("native key");
    assert_eq!(fixture.status(&native), 401);
    let reply = fixture.send(Sent {
        origin: None,
        ..Sent::new(&native, LIST)
    });
    assert_eq!(reply.status, 200);
}

/// 网页就算拿到了码和钥匙，也过不了来源和 `Host` 这一关。
#[test]
fn web_pages_cannot_pose_as_the_extension() {
    let fixture = Fixture::new("external-web");
    let key = fixture.pair();
    let code = fixture.code();
    for origin in [
        "https://example.com",
        "http://127.0.0.1:47630",
        "null",
        "https://chrome-extension",
        "chrome-extension://",
        "chrome-extension://a/https://b",
    ] {
        let reply = fixture.send(Sent {
            origin: Some(origin),
            ..Sent::new(&key, LIST)
        });
        assert_eq!(
            (reply.status, reply.code().as_str()),
            (403, "forbidden"),
            "{origin}"
        );
        assert!(reply.header("access-control-allow-origin").is_none());
        assert_eq!(fixture.try_pair(&code, Some(origin)).0.status, 403);
        let preflight = fixture.send(Sent {
            method: "OPTIONS",
            origin: Some(origin),
            ..Sent::new(&key, LIST)
        });
        assert_eq!(preflight.status, 403);
        assert!(preflight.header("access-control-allow-origin").is_none());
    }
    for host in [
        "example.com".to_string(),
        format!("evil.test:{}", fixture.port()),
    ] {
        let reply = fixture.send(Sent {
            host: Some(host),
            ..Sent::new(&key, LIST)
        });
        assert_eq!(reply.status, 403);
    }
    let preflight = fixture.send(Sent {
        method: "OPTIONS",
        ..Sent::new(&key, LIST)
    });
    assert_eq!(preflight.status, 204);
    assert_eq!(
        preflight.header("access-control-allow-origin"),
        Some(EXTENSION)
    );
}

#[test]
fn a_pairing_code_works_once() {
    let fixture = Fixture::new("external-once");
    let code = fixture.code();
    let (_, key) = fixture.try_pair(&code, Some(EXTENSION));
    assert!(fixture.api().clients().expect("clients").code.is_none());
    assert_eq!(fixture.status(&key.expect("key")), 200);
    assert_eq!(fixture.try_pair(&code, Some(EXTENSION)).0.status, 401);
    assert_eq!(fixture.status(&code), 401, "码不能当钥匙用");
    assert_eq!(fixture.api().clients().expect("clients").clients.len(), 1);
    // 新的一串出来，旧的就作废。
    let replaced = fixture.code();
    let current = fixture.code();
    assert_eq!(fixture.status(&current), 401, "码只能用来配对");
    assert_eq!(fixture.try_pair(&replaced, Some(EXTENSION)).0.status, 401);
    assert_eq!(fixture.try_pair(&current, Some(EXTENSION)).0.status, 200);
}

#[test]
fn a_pairing_code_expires() {
    let fixture = Fixture::new("external-expired");
    let code = fixture.code();
    fixture.api().shared.book.expire_code();
    assert_eq!(fixture.try_pair(&code, Some(EXTENSION)).0.status, 401);
    assert!(fixture.api().clients().expect("clients").code.is_none());
}

#[test]
fn wrong_codes_do_not_void_the_open_one() {
    let fixture = Fixture::new("external-guess");
    let code = fixture.code();
    for _ in 0..20 {
        let guess = Key::random().expect("key");
        assert_eq!(fixture.try_pair(&guess, Some(EXTENSION)).0.status, 401);
    }
    assert_eq!(fixture.try_pair(&code, Some(EXTENSION)).0.status, 200);
}

/// 回答没送到时同一串码再来一次：换一把钥匙，名单上还是一个。用过钥匙、换了来源都不行。
#[test]
fn a_lost_pairing_answer_can_be_retried() {
    let fixture = Fixture::new("external-retry");
    let code = fixture.code();
    let (_, unheard) = fixture.try_pair(&code, Some(EXTENSION));
    let other = Some("chrome-extension://ponmlkjihgfedcbaponmlkjihgfedcba");
    assert_eq!(fixture.try_pair(&code, other).0.status, 401);
    let (reply, key) = fixture.try_pair(&code, Some(EXTENSION));
    assert_eq!(reply.status, 200);
    let key = key.expect("key");
    assert_eq!(fixture.api().clients().expect("clients").clients.len(), 1);
    assert_eq!(fixture.status(&unheard.expect("first key")), 401);
    assert_eq!(fixture.status(&key), 200);
    assert_eq!(fixture.try_pair(&code, Some(EXTENSION)).0.status, 401);
    assert_eq!(fixture.status(&key), 200);
}

#[test]
fn replayed_altered_and_relayed_requests_are_refused() {
    let mut fixture = Fixture::new("external-replay");
    let key = fixture.pair();
    let nonce = signing::nonce().expect("nonce");
    let time = now_unix_millis();
    let again = |fixture: &Fixture, port| {
        fixture.send(Sent {
            nonce: nonce.clone(),
            time,
            signed_port: port,
            ..Sent::new(&key, LIST)
        })
    };
    assert_eq!(again(&fixture, None).status, 200);
    assert_eq!(again(&fixture, None).code(), "replayed");
    let altered = fixture.send(Sent {
        signed_body: Some("[]".to_string()),
        ..Sent::new(&key, ADD)
    });
    assert_eq!(altered.status, 401);
    // 抢了端口的程序把签给它的请求转过来，端口对不上。
    let relayed = Some(fixture.port().wrapping_add(1));
    let reply = fixture.send(Sent {
        signed_port: relayed,
        ..Sent::new(&key, LIST)
    });
    assert_eq!(reply.status, 401);
    let stale = fixture.send(Sent {
        time: time - 2 * signing::TIME_WINDOW_MS,
        ..Sent::new(&key, LIST)
    });
    assert_eq!(stale.code(), "clockSkew");
    // 重启后随机数忘了，重启前签的也不收。
    fixture.restart();
    assert_eq!(again(&fixture, None).code(), "clockSkew");
}

#[test]
fn input_is_bounded_and_unknown_routes_are_refused() {
    let fixture = Fixture::new("external-input");
    let key = fixture.pair();
    assert_eq!(
        fixture.send(Sent::new(&key, "/external/v1/nothing")).status,
        404
    );
    assert_eq!(
        fixture
            .send(Sent {
                method: "GET",
                ..Sent::new(&key, LIST)
            })
            .status,
        404
    );
    assert_eq!(fixture.send(Sent::new(&key, ADD)).code(), "invalidInput");
    let nameless = fixture.code();
    assert_eq!(
        fixture.send(Sent::new(&nameless, PAIR)).code(),
        "invalidInput"
    );
}

/// 收集记在哪个程序名下，过后能说「今天收了几项」。
#[test]
fn use_and_collections_are_counted_per_client() {
    let fixture = Fixture::new("external-use");
    fixture.pair();
    let book = &fixture.api().shared.book;
    let client = book.read().expect("book").clients[0].clone();
    assert!(book.note_use(&client, 0).expect("note"));
    let client = book.read().expect("book").clients[0].clone();
    assert!(
        !book.note_use(&client, 0).expect("note"),
        "一分钟内不重复写盘"
    );
    book.note_use(&client, 3).expect("note");
    book.note_use(&client, 5).expect("note");
    let shown = fixture.api().clients().expect("clients").clients.remove(0);
    let counts = shown.recent_collections.iter().map(|batch| batch.count);
    assert_eq!(counts.sum::<usize>(), 8);
}

#[test]
fn a_second_instance_takes_over_when_the_first_exits() {
    let mut fixture = Fixture::new("external-second");
    let key = fixture.pair();
    let second = fixture.start();
    std::thread::sleep(Duration::from_millis(200));
    assert!(second.port().is_none(), "同一个服务目录只有一个在听");
    assert!(!second.status().ready);
    let shown = second.clients().expect("clients");
    assert_eq!(shown.service, ExternalService::OtherInstance);
    assert_eq!(shown.clients.len(), 1);
    assert!(second.begin_pairing().is_err(), "码给了也连不到这个窗口");
    fixture.api = None;
    wait_for_port(&second);
    fixture.api = Some(second);
    assert_eq!(fixture.status(&key), 200);
}

#[test]
fn a_taken_port_moves_on_to_the_next() {
    // 系统给的端口后面一个也空着才能测，不空就换一个再来。
    let (taken, next) = (0..50)
        .find_map(|_| {
            let taken = TcpListener::bind((LOOPBACK_HOST, 0)).ok()?;
            let next = taken.local_addr().ok()?.port().checked_add(1)?;
            TcpListener::bind((LOOPBACK_HOST, next)).ok()?;
            Some((taken, next))
        })
        .expect("two adjacent ports");
    let fixture = Fixture::new("external-taken");
    let other = fixture.root.join("other");
    fs::create_dir_all(&other).expect("other root");
    let api = ExternalApi::start(
        &other,
        fixture.state.clone(),
        Arc::default(),
        next - 1..=next,
    )
    .expect("start");
    wait_for_port(&api);
    assert_eq!(api.port(), Some(next));
    // 都占着时说用不了，不给码。
    let third = fixture.root.join("third");
    fs::create_dir_all(&third).expect("third root");
    let blocked = ExternalApi::start(
        &third,
        fixture.state.clone(),
        Arc::default(),
        next - 1..=next,
    )
    .expect("start");
    let shown = blocked.clients().expect("clients");
    assert_eq!(shown.service, ExternalService::Unavailable);
    assert!(blocked.begin_pairing().is_err());
    drop(taken);
}

/// 旧令牌文件删掉，并提醒扩展要更新；连上新的扩展后不再提。
#[test]
fn the_former_token_file_is_retired() {
    let mut fixture = Fixture::new("external-legacy");
    let legacy = fixture.root.join(LEGACY_CONNECTION_FILE);
    fs::write(&legacy, r#"{"token":"old"}"#).expect("legacy file");
    fixture.restart();
    assert!(!legacy.exists());
    assert!(fixture.api().clients().expect("clients").extension_outdated);
    fixture.pair();
    assert!(!fixture.api().clients().expect("clients").extension_outdated);
}

/// 名单坏了不能拖垮接口：挪到旁边留底，从空的开始。
#[test]
fn an_unreadable_book_is_set_aside() {
    let fixture = Fixture::new("external-broken");
    let key = fixture.pair();
    let file = fixture.root.join("external-clients.dat");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&file).expect("metadata").permissions().mode();
        assert_eq!(mode & 0o077, 0, "别的用户读不到钥匙");
    }
    for kept in 1..=2 {
        fs::write(&file, b"broken").expect("break");
        assert_eq!(fixture.status(&key), 401);
        let aside = fs::read_dir(&fixture.root).expect("root").flatten();
        let aside = aside.filter(|one| one.path().extension() == Some("unreadable".as_ref()));
        assert_eq!(aside.count(), kept, "后一份不盖掉前一份");
    }
    // 只改了一个字节的也是坏了。
    let key = fixture.pair();
    let mut bytes = fs::read(&file).expect("book");
    *bytes.last_mut().expect("not empty") ^= 1;
    fs::write(&file, bytes).expect("break");
    assert_eq!(fixture.status(&key), 401);
    fixture.pair();
}

/// 放一个读不出来的名单在那里，返回挪开的那份好的。
fn block_book(fixture: &Fixture) -> (PathBuf, PathBuf) {
    let file = fixture.root.join("external-clients.dat");
    let away = fixture.root.join("away");
    fs::rename(&file, &away).expect("move");
    fs::create_dir(&file).expect("something that cannot be read");
    (file, away)
}

/// 暂时读不到（占着、解不开）不算坏：不挪走，说清楚，好了接着用。
#[test]
fn a_book_that_cannot_be_read_for_now_is_left_alone() {
    let fixture = Fixture::new("external-sealed");
    let key = fixture.pair();
    let (file, away) = block_book(&fixture);
    assert_eq!(
        fixture.send(Sent::new(&key, LIST)).code(),
        "clientsUnreadable"
    );
    let shown = fixture.api().clients().expect("clients");
    assert!(shown.unreadable && shown.clients.is_empty());
    fs::remove_dir(&file).expect("still there");
    fs::rename(&away, &file).expect("move back");
    assert_eq!(fixture.status(&key), 200);
    assert!(!fixture.api().clients().expect("clients").unreadable);
}

/// 一直读不出来的，用户看过说明再连新的，就把它留底、从空名单开始。
#[test]
fn an_unreadable_book_is_replaced_once_the_user_knows() {
    let fixture = Fixture::new("external-start-over");
    let key = fixture.pair();
    let (file, _) = block_book(&fixture);
    // 界面还没说过的，头一次只说，不动它。
    let told = fixture.api().begin_pairing().expect("told");
    assert!(told.unreadable && told.code.is_none());
    assert!(file.is_dir());
    let started = fixture.api().begin_pairing().expect("started over");
    assert!(!started.unreadable && started.code.is_some());
    let kept = fs::read_dir(&fixture.root).expect("root").flatten();
    let mut kept = kept.filter(|one| one.path().extension() == Some("unreadable".as_ref()));
    assert!(kept.next().is_some_and(|one| one.path().is_dir()));
    assert_eq!(fixture.status(&key), 401);
    fixture.pair();
}

/// 更新的版本写的范围这里不认识：只忽略那一项，改写名单时也不丢。
#[test]
fn an_unknown_scope_is_ignored_and_kept() {
    let fixture = Fixture::new("external-scope");
    let key = fixture.pair();
    let file = fixture.root.join("external-clients.dat");
    let mut stored: Value =
        serde_json::from_slice(&protect::read(&file).expect("read")).expect("JSON");
    stored["clients"][0]["scopes"] = json!(["collect", "annotate"]);
    protect::write(&file, stored.to_string().as_bytes()).expect("write");
    let health = fixture.send(Sent::new(&key, HEALTH)).json();
    assert_eq!(health["scopes"], json!(["collect"]));
    let stored: Value = serde_json::from_slice(&protect::read(&file).expect("read")).expect("JSON");
    assert_eq!(
        stored["clients"][0]["scopes"],
        json!(["collect", "annotate"])
    );
    assert!(stored["clients"][0]["lastUsedAt"].is_string(), "名单改写过");
}

/// 内置调试页的签名只对自己的地址有效。
#[test]
fn the_playground_signs_for_this_server_only() {
    let fixture = Fixture::new("external-playground");
    let base = fixture.api().status().base_url;
    let url = format!("{base}/repositories:list");
    let headers = fixture.api().sign("POST", &url, b"{}").expect("signed");
    let head = headers
        .iter()
        .map(|(name, value)| format!("{name}: {value}\r\n"))
        .collect::<String>();
    let port = fixture.port();
    let reply = raw(
        port,
        &format!("POST {LIST} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nContent-Length: 2\r\n{head}\r\n{{}}"),
    );
    assert_eq!(reply.status, 200);
    assert!(fixture.api().clients().expect("clients").clients.is_empty());
    for url in [
        "https://example.com/a",
        "http://127.0.0.1:1/a",
        &format!("http://127.0.0.1:{port}0/a"),
    ] {
        assert!(fixture.api().sign("POST", url, b"").is_err(), "{url}");
    }
}
