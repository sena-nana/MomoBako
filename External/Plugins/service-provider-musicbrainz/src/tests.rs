//! 对着本机假服务端测一整次查询：命中、没有结果、限流、断网、应答太大和看不懂的应答。

use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpListener},
    thread::{self, JoinHandle},
};

use super::*;

/// 只答一次的假服务端，交回收到的请求原文。
fn serve(answer: Vec<u8>) -> (SocketAddr, JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let address = listener.local_addr().expect("address");
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept");
        let mut request = Vec::new();
        let mut buffer = [0; 4096];
        while !request.windows(4).any(|part| part == b"\r\n\r\n") {
            let read = stream.read(&mut buffer).expect("request");
            assert!(read > 0, "请求没有发完");
            request.extend_from_slice(&buffer[..read]);
        }
        // 客户端嫌应答太大时会先断开，写不完不算错。
        let _ = stream.write_all(&answer);
        String::from_utf8(request).expect("request text")
    });
    (address, server)
}

fn http(status: &str, headers: &str, body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n{body}",
        body.len()
    )
    .into_bytes()
}

fn wanted() -> Value {
    json!({
        "query": { "title": "夜航", "artist": "林间", "album": "夜航" },
        "match": { "durationMs": 316000 }
    })
}

fn ask(answer: Vec<u8>) -> (Result<Value, String>, String) {
    let (address, server) = serve(answer);
    let result = search(wanted(), &Endpoint::local(address));
    (result, server.join().expect("server"))
}

/// 照 WS/2 录音搜索的 JSON 形状写的样例，内容是编的。
const HIT: &str = include_str!("tests/recording-search.json");

#[test]
fn a_hit_becomes_ranked_candidates() {
    let (result, request) = ask(http("200 OK", "", HIT));
    let answer = result.expect("answer");
    assert_eq!(answer["status"], "found");
    let candidates = answer["candidates"].as_array().expect("candidates");
    assert_eq!(
        candidates.len(),
        2,
        "同名的翻唱和别的歌不要：{candidates:?}"
    );
    assert_eq!(candidates[0]["confidence"], 1.0);
    assert_eq!(
        candidates[0]["fields"],
        json!({
            "title": "夜航", "artist": "林间", "album": "夜航", "albumArtist": "林间",
            "year": 2024, "releaseDate": "2024-05-01", "trackNumber": 2, "discNumber": 1,
            "musicBrainzId": "11111111-1111-4111-8111-111111111111"
        })
    );
    // 现场版：时长差得远，专辑对不上，黑胶的音轨号不是数字。
    let live = &candidates[1]["fields"];
    assert!(candidates[1]["confidence"].as_f64() < Some(0.9));
    assert_eq!(live["album"], "港口现场");
    assert_eq!(live["artist"], "林间 & 北纬");
    assert!(live.get("trackNumber").is_none() && live.get("albumArtist").is_none());

    let line = request.lines().next().expect("request line");
    assert!(line.starts_with("GET /ws/2/recording?query=%2Brecording%3A%22"));
    assert!(line.contains("&fmt=json&limit=10 "));
    assert!(!request.contains("316000"), "时长只在本机比对，不发出去");
    let agent = request
        .lines()
        .find(|line| line.to_lowercase().starts_with("user-agent:"))
        .expect("user agent");
    assert!(agent.contains("MomoBako/") && agent.contains("https://github.com/"));
    assert!(!agent.contains('@'));
}

#[test]
fn no_result_is_not_an_error() {
    let (result, _) = ask(http("200 OK", "", r#"{"count":0,"recordings":[]}"#));
    assert_eq!(result, Ok(json!({ "status": "notFound" })));
    // 没有标题时不联网。
    let nowhere = Endpoint::local("127.0.0.1:1".parse().expect("address"));
    let result = search(json!({ "query": { "artist": "林间" } }), &nowhere);
    assert_eq!(result, Ok(json!({ "status": "notFound" })));
}

#[test]
fn throttling_carries_the_wait_the_service_asked_for() {
    let (result, _) = ask(http("503 Service Unavailable", "Retry-After: 7\r\n", "{}"));
    assert_eq!(
        result,
        Ok(json!({ "status": "throttled", "retryAfterSeconds": 7 }))
    );
    let (result, _) = ask(http("429 Too Many Requests", "", "{}"));
    assert_eq!(
        result,
        Ok(json!({ "status": "throttled", "retryAfterSeconds": null }))
    );
}

#[test]
fn a_dropped_or_refused_connection_is_a_network_error() {
    // 没人监听的端口：先占一个再放掉。
    let closed = TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .expect("address");
    let result = search(wanted(), &Endpoint::local(closed)).expect("answer");
    assert_eq!(result["status"], "networkError");
    assert!(!result["message"]
        .as_str()
        .expect("message")
        .contains("query="));

    let mut cut = http("200 OK", "", HIT);
    cut.truncate(300);
    let (result, _) = ask(cut);
    assert_eq!(result.expect("answer")["status"], "networkError");
}

#[test]
fn oversized_malformed_and_unexpected_answers_are_errors() {
    let huge = format!("{{\"recordings\":[],\"pad\":\"{}\"}}", "x".repeat(5 << 20));
    let (result, _) = ask(http("200 OK", "", &huge));
    assert!(result.expect_err("too large").contains("太大"));
    for body in ["{\"recordings\":[{\"id\":", "<html></html>", "[]", "{}"] {
        let (result, _) = ask(http("200 OK", "", body));
        assert!(result.expect_err("malformed").contains("读不懂"), "{body}");
    }
    let (result, _) = ask(http("400 Bad Request", "", "{}"));
    assert!(result.expect_err("status").contains("400"));
}

#[test]
fn other_methods_are_refused() {
    let request = PluginCallEnvelope {
        method: "provider.somethingElse".into(),
        payload: json!({}),
        runtime: Default::default(),
    };
    assert!(handle_call(request).is_err());
}
