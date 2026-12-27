//! 不讲理的对方和出错的系统：声明超大长度、慢慢发、占满连接、接连接出错、钟被拨动、下载途中断开。

use super::super::collecting::Collecting;
use super::super::http::MAX_BODY;
use super::super::listen::{ACCEPT_FAULTS, MAX_CONNECTIONS};
use super::*;
use crate::services::repository::ExternalGate;
use std::sync::mpsc;
use std::thread;

fn connect(port: u16) -> TcpStream {
    let stream = TcpStream::connect((LOOPBACK_HOST, port)).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .expect("read timeout");
    stream
}

/// 声明多长都不会照着分配内存，也不等正文，回完就断。
#[test]
fn a_huge_declared_length_is_refused_at_once() {
    let fixture = Fixture::new("external-huge");
    let key = fixture.pair();
    let port = fixture.port();
    let head = format!("POST {ADD} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n");
    for length in [MAX_BODY as u64 + 1, 1 << 40, i64::MAX as u64] {
        let reply = raw(port, &format!("{head}Content-Length: {length}\r\n\r\n"));
        assert_eq!(
            (reply.status, reply.code().as_str()),
            (413, "payloadTooLarge")
        );
    }
    let absurd = raw(port, &format!("{head}Content-Length: {}\r\n\r\n", u64::MAX));
    assert!((400..500).contains(&absurd.status));
    // 不说多长，一直往里送的，读到上限为止。
    let mut stream = connect(port);
    let chunk = vec![b'a'; MAX_BODY + 1];
    let _ = write!(
        stream,
        "{head}Transfer-Encoding: chunked\r\n\r\n{:x}\r\n",
        chunk.len()
    );
    let _ = stream.write_all(&chunk);
    let mut reply = Vec::new();
    let _ = stream.read_to_end(&mut reply);
    assert!(!reply.starts_with(b"HTTP/1.1 200"));
    assert_eq!(fixture.status(&key), 200);
}

#[test]
fn slow_heads_and_bodies_are_cut_off() {
    let fixture = Fixture::new("external-slow");
    let key = fixture.pair();
    let port = fixture.port();
    let started = Instant::now();
    let mut dripping = connect(port);
    let mut reply = Vec::new();
    for byte in b"POST /external/v1/health HTTP/1.1\r\nX-Slow: 1"
        .iter()
        .cycle()
    {
        if dripping.write_all(&[*byte]).is_err() || started.elapsed() > Duration::from_secs(8) {
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }
    let _ = dripping.read_to_end(&mut reply);
    assert!(
        started.elapsed() < Duration::from_secs(8),
        "一点点发也有总时限"
    );
    assert!(!reply.starts_with(b"HTTP/1.1 200"));
    let body = raw(
        port,
        &format!("POST {ADD} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Length: 10\r\n\r\n{{"),
    );
    assert_eq!((body.status, body.code().as_str()), (408, "timeout"));
    assert_eq!(fixture.status(&key), 200);
}

/// 连接占满以后新的排着，占着不说话的到时限让出来。
#[test]
fn silent_connections_cannot_hold_the_service() {
    let fixture = Fixture::new("external-full");
    let key = fixture.pair();
    let port = fixture.port();
    let silent = (0..2 * MAX_CONNECTIONS)
        .map(|_| connect(port))
        .collect::<Vec<_>>();
    assert_eq!(fixture.status(&key), 200);
    drop(silent);
}

#[test]
fn accept_errors_are_ridden_out_and_a_broken_listener_is_replaced() {
    let fixture = Fixture::new("external-accept");
    let key = fixture.pair();
    let port = fixture.port();
    let faults = &fixture.api().shared.accept_faults;
    faults.store(3, Ordering::Release);
    assert_eq!(fixture.status(&key), 200);
    // 接手过的那一次先等着，下一条连接才让它转起来。
    assert_eq!(fixture.status(&key), 200);
    assert_eq!(fixture.port(), port, "偶尔出错不换端口");
    faults.store(ACCEPT_FAULTS as usize, Ordering::Release);
    let _ = TcpStream::connect((LOOPBACK_HOST, port));
    let started = Instant::now();
    while fixture.api().port().is_some() {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "监听坏了要看得出来"
        );
        thread::sleep(Duration::from_millis(5));
    }
    let shown = fixture.api().clients().expect("clients");
    assert_eq!(shown.service, ExternalService::Unavailable);
    wait_for_port(fixture.api());
    assert_eq!(fixture.status(&key), 200);
}

/// 钟往回拨以后，照新的钟签的请求照样收，用过的随机数还是不收。
#[test]
fn a_clock_set_back_does_not_lock_clients_out() {
    let fixture = Fixture::new("external-clock");
    let key = fixture.pair();
    let hour = 60 * 60 * 1000;
    fixture
        .api()
        .shared
        .clock_shift
        .store(-hour, Ordering::Release);
    assert_eq!(fixture.send(Sent::new(&key, LIST)).code(), "clockSkew");
    let nonce = signing::nonce().expect("nonce");
    let shifted = || Sent {
        time: now_unix_millis() - hour,
        nonce: nonce.clone(),
        ..Sent::new(&key, LIST)
    };
    assert_eq!(fixture.send(shifted()).status, 200);
    assert_eq!(fixture.send(shifted()).code(), "replayed");
}

/// 发出一半就停住的下载源。交回地址、「开始下载了」和「放行」。
fn stalling_download() -> (String, mpsc::Receiver<()>, mpsc::Sender<()>) {
    let listener = TcpListener::bind((LOOPBACK_HOST, 0)).expect("bind");
    let url = format!("http://{}/a.txt", listener.local_addr().expect("address"));
    let (started, on_start) = mpsc::channel();
    let (go, on_go) = mpsc::channel::<()>();
    thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let _ = stream.read(&mut [0; 2048]);
        let _ = stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\nab");
        let _ = started.send(());
        let _ = on_go.recv();
        let _ = stream.write_all(b"cd");
    });
    (url, on_start, go)
}

/// 登记一次，返回编号。
fn begin(fixture: &Fixture, key: &Key, url: &str, filename: &str) -> String {
    let reply = fixture.send(Sent {
        body: fixture.wanted(None, url, filename),
        ..Sent::new(key, ADD)
    });
    assert_eq!(
        (reply.status, &reply.json()["status"]),
        (202, &json!("running"))
    );
    reply.json()["requestId"].as_str().expect("id").to_string()
}

/// 下载时不占写锁；下载到一半断开的，下载完也不入库。
#[test]
fn a_client_disconnected_while_downloading_adds_nothing() {
    let fixture = Fixture::new("external-midway");
    let key = fixture.pair();
    for (filename, disconnect) in [("kept.txt", false), ("gone.txt", true)] {
        let (url, started, go) = stalling_download();
        let reply = thread::scope(|scope| {
            let sent = scope.spawn(|| {
                let id = begin(&fixture, &key, &url, filename);
                let done = || fixture.outcome(&id);
                wait_until(done)
            });
            started
                .recv_timeout(Duration::from_secs(5))
                .expect("download started");
            assert!(fixture.api().shared.write_lock.try_lock().is_ok());
            if disconnect {
                fixture.api().disconnect(&key.id()).expect("disconnect");
            }
            go.send(()).expect("go on");
            sent.join().expect("reply")
        });
        if disconnect {
            assert_eq!(reply["failed"][0]["code"], "clientDisconnected", "{reply}");
            assert!(reply["imported"].as_array().expect("imported").is_empty());
        } else {
            assert_eq!(reply["status"], "success", "{reply}");
            assert_eq!(reply["imported"][0]["path"], filename);
        }
    }
}

/// 门面放掉（退出程序）时，还在下载的停下，什么也不入库。
#[test]
fn closing_stops_a_download_under_way() {
    let mut fixture = Fixture::new("external-closing");
    let key = fixture.pair();
    let shared = fixture.api().shared.clone();
    let book = shared.book.read().expect("book");
    assert_eq!(book.clients[0].client_id, key.id());
    let work = Collecting::new(&shared, book.clients.first()).expect("room");
    let gate = &&work;
    assert!(gate.wanted().is_ok());
    fixture.api = None;
    assert_eq!(gate.wanted().expect_err("closing").code, "notReady");
    assert!(gate.admit().is_err());
}

/// 收东西的请求有自己的名额，满了马上说，别的请求不受影响。
#[test]
fn downloads_cannot_take_every_connection() {
    let fixture = Fixture::new("external-busy");
    let key = fixture.pair();
    let all = u32::try_from(MAX_COLLECTING).expect("count");
    let collecting = fixture.api().shared.collecting.clone();
    let taken = collecting.try_acquire_many(all);
    let taken = taken.expect("all of them");
    let body = json!({ "repoId": fixture.repo_id, "items": [] }).to_string();
    let send = || {
        fixture.send(Sent {
            body: body.clone(),
            ..Sent::new(&key, ADD)
        })
    };
    let refused = send();
    assert_eq!((refused.status, refused.code().as_str()), (503, "busy"));
    assert_eq!(fixture.status(&key), 200);
    drop(taken);
    assert_eq!(send().status, 202);
}

/// 另一个窗口里断开，要等这边正在入库的那一批结束。
#[test]
fn disconnecting_elsewhere_waits_for_the_import() {
    let fixture = Fixture::new("external-elsewhere");
    let key = fixture.pair();
    let other = fixture.start();
    let importing = fixture.api().shared.importing().expect("lock");
    let (done, on_done) = mpsc::channel();
    thread::scope(|scope| {
        scope.spawn(|| {
            other.disconnect(&key.id()).expect("disconnect");
            done.send(()).expect("done");
        });
        assert!(on_done.recv_timeout(Duration::from_millis(300)).is_err());
        drop(importing);
        on_done
            .recv_timeout(Duration::from_secs(5))
            .expect("goes on once the import is over");
    });
    assert_eq!(fixture.status(&key), 401);
}

/// 以前被中途结束的下载，下次抢到服务权时清掉。
#[test]
fn leftover_downloads_are_cleared_on_start() {
    let mut fixture = Fixture::new("external-leftover");
    let leftover = fixture
        .state
        .root_path()
        .join("external-imports/external-1");
    fs::create_dir_all(&leftover).expect("leftover");
    fs::write(leftover.join("half.bin"), "half").expect("half");
    // 别的窗口在管时不动：那边可能正在下载。
    let second = fixture.start();
    assert!(second.port().is_none());
    assert!(leftover.exists());
    drop(second);
    fixture.restart();
    assert!(!leftover.exists());
}

/// 一开始连线程都起不来的，由常驻的线程隔一会儿再起，不用重启程序，也不用谁来看状态。
#[test]
fn a_service_thread_that_did_not_start_is_tried_again() {
    let mut fixture = Fixture::new("external-thread");
    let key = fixture.pair();
    fixture.api = None;
    let api = ExternalApi::idle(&fixture.root, fixture.state.clone(), Arc::default());
    let api = api.expect("API");
    api.shared.thread_faults.store(1, Ordering::Release);
    api.launch(0..=0);
    let shown = api.clients().expect("clients");
    assert_eq!(shown.service, ExternalService::Unavailable);
    api.tend();
    assert!(api.port().is_none(), "刚试过的先等一会儿");
    let started = Instant::now();
    while api.port().is_none() {
        assert!(started.elapsed() < Duration::from_secs(15), "no port");
        thread::sleep(Duration::from_millis(100));
        api.tend();
    }
    fixture.api = Some(api);
    assert_eq!(fixture.status(&key), 200);
}
