//! 对着本机假服务端测一整次查询。应答照公开接口的形状写，内容是编的。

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

fn ask(id: Value, status: &str, body: &str) -> (Result<Value, String>, String) {
    let answer = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let (address, server) = serve(answer.into_bytes());
    let result = lookup(&json!({ "id": id }), &Endpoint::local(address));
    (result, server.join().expect("server"))
}

#[test]
fn a_subject_becomes_a_candidate() {
    let subject = json!({
        "id": 412207, "type": 2, "name": "潮鳴りの駅", "name_cn": "潮声车站",
        "date": "2026-10-08", "eps": 12, "total_episodes": 15, "nsfw": false,
        "images": { "large": "https://lain.bgm.tv/l/a.jpg", "common": "https://lain.bgm.tv/c/a.jpg" }
    });
    let page = json!(" https://bgm.tv/subject/412207/?from=search#top ");
    let (result, request) = ask(page, "200 OK", &subject.to_string());
    let result = result.expect("answer");
    assert_eq!(result["sourceUrl"], "https://bgm.tv/subject/412207");
    assert_eq!(
        result["candidate"],
        json!({
            "source": "bangumi",
            "confidence": "external-id",
            "fields": {
                "bangumiId": "412207", "title": "潮声车站", "originalTitle": "潮鳴りの駅",
                "airDate": "2026-10-08", "year": 2026, "episodeCount": 12,
                "cover": "https://lain.bgm.tv/l/a.jpg"
            }
        })
    );
    assert!(request.starts_with("GET /v0/subjects/412207 "), "{request}");
    let agent = request
        .lines()
        .find(|line| line.to_lowercase().starts_with("user-agent:"))
        .expect("user agent");
    assert!(agent.contains("MomoBako/") && agent.contains("https://github.com/"));
}

/// 没有的内容不编：中文名是空的用原名，没定日期、集数和封面就没有这几个字段。
#[test]
fn missing_facts_are_left_out() {
    let subject = json!({
        "type": 2, "name": "Untitled", "name_cn": "", "date": null,
        "eps": 0, "total_episodes": 0, "images": null
    });
    let (result, _) = ask(json!(7), "200 OK", &subject.to_string());
    assert_eq!(
        result.expect("answer")["candidate"]["fields"],
        json!({ "bangumiId": "7", "title": "Untitled", "originalTitle": "Untitled" })
    );
}

#[test]
fn failures_say_why() {
    let nobody = Endpoint::local("127.0.0.1:1".parse().expect("address"));
    for id in [
        json!(null),
        json!(""),
        json!("RJ123456"),
        json!("../me"),
        json!("https://bgm.tv/ep/123"),
    ] {
        let error = lookup(&json!({ "id": id }), &nobody).expect_err("不是编号");
        assert!(error.contains("一串数字"), "{error}");
    }
    let error = lookup(&json!({ "id": "7" }), &nobody).expect_err("没有服务");
    assert!(error.contains("连不上"), "{error}");
    for (status, body, reason) in [
        ("404 Not Found", "{}", "没有这个编号"),
        ("503 Service Unavailable", "", "暂时不能用"),
        ("429 Too Many Requests", "", "过一会儿再试"),
        ("500 Internal Server Error", "", "500"),
        ("200 OK", "<html>", "读不懂"),
        ("200 OK", r#"{"type":1,"name":"书"}"#, "不是动画"),
    ] {
        let error = ask(json!("7"), status, body).0.expect_err(reason);
        assert!(error.contains(reason), "{error}");
    }
    let error = ask(json!("7"), "200 OK", &" ".repeat(4 * 1024 * 1024 + 1))
        .0
        .expect_err("太大");
    assert!(error.contains("太大"), "{error}");
}
