//! 收集先登记再来问：同一个编号只收一次，各程序只看得到自己的，是谁收的按钥匙说。

use super::*;
use std::sync::atomic::AtomicUsize;

/// 能接几次就数几次的下载源。
fn counting_source() -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind((LOOPBACK_HOST, 0)).expect("bind");
    let url = format!("http://{}/a.txt", listener.local_addr().expect("address"));
    let served = Arc::new(AtomicUsize::default());
    let count = served.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.expect("stream");
            // 每次的内容都不一样，不然第二件算库里有了。
            let body = count.fetch_add(1, Ordering::AcqRel) + 10;
            let _ = stream.read(&mut [0; 2048]);
            let head = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close";
            let _ = stream.write_all(format!("{head}\r\n\r\n{body}").as_bytes());
        }
    });
    (url, served)
}

fn done(fixture: &Fixture, key: &Key, id: &str) -> Value {
    wait_until(|| {
        let reply = fixture.ask(key, id);
        assert!(reply.header(signing::SIGNATURE_HEADER).is_some());
        match reply.status {
            202 => None,
            200 => Some(reply.json()),
            status => panic!("{status}"),
        }
    })
}

/// 回答丢了再发一遍，不会收两次；收完以后再发，拿到的就是结果。
#[test]
fn a_repeated_collection_is_recognised() {
    let fixture = Fixture::new("external-repeat");
    let key = fixture.pair();
    let (url, served) = counting_source();
    let id = "0123-4567-abcd";
    let send = || {
        fixture.send(Sent {
            body: fixture.wanted(Some(id), &url, "a.txt"),
            ..Sent::new(&key, ADD)
        })
    };
    let first = send();
    assert_eq!(
        (first.status, first.json()["requestId"].as_str()),
        (202, Some(id))
    );
    assert!([200, 202].contains(&send().status));
    let result = done(&fixture, &key, id);
    assert_eq!(
        (&result["status"], &result["requestId"]),
        (&json!("success"), &json!(id))
    );
    let again = send();
    assert_eq!((again.status, again.json()), (200, result));
    assert_eq!(served.load(Ordering::Acquire), 1);
    let shown = fixture.api().clients().expect("clients").clients.remove(0);
    let counts = shown.recent_collections.iter().map(|batch| batch.count);
    assert_eq!(counts.sum::<usize>(), 1);
}

#[test]
fn a_result_is_told_only_to_the_client_that_asked_for_it() {
    let mut fixture = Fixture::new("external-own-result");
    let key = fixture.pair();
    let other = fixture.pair();
    let (url, _) = counting_source();
    let id = "abcdefgh";
    fixture.send(Sent {
        body: fixture.wanted(Some(id), &url, "a.txt"),
        ..Sent::new(&key, ADD)
    });
    done(&fixture, &key, id);
    let refused = fixture.ask(&other, id);
    assert_eq!(
        (refused.status, refused.code().as_str()),
        (404, "requestNotFound")
    );
    // 重启以后忘了，要说得出来是不知道，不是失败。
    fixture.restart();
    assert_eq!(fixture.ask(&key, id).code(), "requestNotFound");
    for id in ["short", "../../etc/passwd", &"a".repeat(65)] {
        let refused = fixture.send(Sent {
            body: fixture.wanted(Some(id), &url, "a.txt"),
            ..Sent::new(&key, ADD)
        });
        assert_eq!(refused.code(), "invalidInput", "{id}");
    }
}

/// 请求里自称是谁不算，按钥匙的主人记。
#[test]
fn who_collected_is_taken_from_the_key() {
    let fixture = Fixture::new("external-who");
    let extension = fixture.pair();
    let (_, native) = fixture.try_pair(&fixture.code(), None);
    let native = native.expect("native key");
    let (url, _) = counting_source();
    for (key, origin, name) in [
        (&extension, Some(EXTENSION), "a.txt"),
        (&native, None, "b.txt"),
    ] {
        let id = format!("collect-{name}").replace('.', "-");
        fixture.send(Sent {
            origin,
            body: fixture.wanted(Some(&id), &url, name),
            ..Sent::new(key, ADD)
        });
        wait_until(|| fixture.outcome(&id));
    }
    let records = fixture.state.list_operations(&fixture.repo_id);
    let records = records.expect("records");
    let records = serde_json::to_string(&records).expect("JSON");
    assert!(records.contains("浏览器扩展收进来 1 项"), "{records}");
    assert!(records.contains("Chrome收进来 1 项"), "{records}");
    assert!(!records.contains("someone-else") && !records.contains("自称"));
}

/// 扩展要去内网取的，得说出在哪个网页上，公网的网页不行；配过对的本机程序直接给的照旧。
#[test]
fn a_private_address_needs_a_private_page() {
    let fixture = Fixture::new("external-page");
    let extension = fixture.pair();
    let (_, native) = fixture.try_pair(&fixture.code(), None);
    let native = native.expect("native key");
    // 测试里本机的下载源算内网。
    let (url, served) = counting_source();
    let collect = |key: &Key, origin, name: &str, page: Option<&str>| {
        let mut body: Value =
            serde_json::from_str(&fixture.wanted(Some(name), &url, name)).expect("body");
        body["items"][0]["pageUrl"] = json!(page);
        fixture.send(Sent {
            origin,
            body: body.to_string(),
            ..Sent::new(key, ADD)
        });
        let result = wait_until(|| fixture.outcome(name));
        result["failed"][0]["code"].as_str().map(str::to_string)
    };
    let refused = Some("privateAddressRefused".to_string());
    let public = Some("https://1.1.1.1/");
    assert_eq!(
        collect(&extension, Some(EXTENSION), "no-page-1", None),
        refused
    );
    assert_eq!(
        collect(&extension, Some(EXTENSION), "public-1", public),
        refused
    );
    assert_eq!(collect(&native, None, "public-2", public), refused);
    assert_eq!(served.load(Ordering::Acquire), 0);
    assert_eq!(
        collect(&extension, Some(EXTENSION), "private-1", Some(&url)),
        None
    );
    assert_eq!(collect(&native, None, "no-page-2", None), None);
}
