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
        // 搜索的条件写在正文里，可能分两次到。
        let head = String::from_utf8_lossy(&request).to_lowercase();
        let (head, _) = head.split_once("\r\n\r\n").expect("head");
        let length = head.split("content-length: ").nth(1);
        let length = length.and_then(|rest| rest.lines().next()?.parse::<usize>().ok());
        while request.len() < head.len() + 4 + length.unwrap_or(0) {
            let read = stream.read(&mut buffer).expect("body");
            assert!(read > 0, "正文没有发完");
            request.extend_from_slice(&buffer[..read]);
        }
        // 客户端嫌应答太大时会先断开，写不完不算错。
        let _ = stream.write_all(&answer);
        String::from_utf8(request).expect("request text")
    });
    (address, server)
}

fn ask(id: Value, status: &str, body: &str) -> (Result<Value, String>, String) {
    call(status, body, |endpoint| {
        lookup(&json!({ "id": id }), endpoint)
    })
}

/// 按名字搜一次。
fn find(query: Value, status: &str, body: &str) -> (Result<Value, String>, String) {
    call(status, body, |endpoint| {
        search::search(&json!({ "query": query }), endpoint)
    })
}

fn call(
    status: &str,
    body: &str,
    ask: impl FnOnce(&Endpoint) -> Result<Value, String>,
) -> (Result<Value, String>, String) {
    let answer = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let (address, server) = serve(answer.into_bytes());
    let result = ask(&Endpoint::local(address));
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
        ("503 Service Unavailable", "", "过一会儿再试"),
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

fn subject(id: u64, name: &str, name_cn: &str, date: &str) -> Value {
    json!({ "id": id, "type": 2, "name": name, "name_cn": name_cn, "date": date, "eps": 12 })
}

fn page(subjects: &[Value]) -> String {
    json!({ "data": subjects, "total": subjects.len(), "limit": 20, "offset": 0 }).to_string()
}

/// 每一季是单独的条目：要的那一季排在前面，标题和季分开写。
#[test]
fn the_wanted_season_comes_first() {
    let mut book = subject(3, "潮鳴りの駅", "潮声车站", "2020-01-01");
    book["type"] = json!(1);
    let body = page(&[
        subject(10, "潮鳴りの駅", "潮声车站", "2024-04-06"),
        book,
        subject(11, "潮鳴りの駅 第2期", "潮声车站 第二季", "2026-10-08"),
        subject(12, "山の手紙", "山谷来信", "2023-01-01"),
    ]);
    let query = json!({ "title": "潮声车站", "seasonTitle": "第二季" });
    let (result, request) = find(query, "200 OK", &body);
    let answer = result.expect("answer");
    let candidates = answer["candidates"].as_array().expect("candidates");
    assert_eq!(candidates.len(), 2, "{candidates:?}");
    assert_eq!(
        candidates[0],
        json!({ "confidence": 1.0, "fields": {
            "bangumiId": "11", "title": "潮声车站", "seasonTitle": "第二季",
            "originalTitle": "潮鳴りの駅 第2期", "airDate": "2026-10-08", "year": 2026,
            "episodeCount": 12
        } })
    );
    assert_eq!(candidates[1]["confidence"], 0.7);
    assert!(candidates[1]["fields"].get("seasonTitle").is_none());
    assert!(
        request.starts_with("POST /v0/search/subjects?limit=20 "),
        "{request}"
    );
    let (_, sent) = request.split_once("\r\n\r\n").expect("body");
    assert_eq!(
        serde_json::from_str::<Value>(sent).expect("JSON"),
        json!({ "keyword": "潮声车站 第二季", "sort": "match", "filter": { "type": [2] } })
    );
}

/// 罗马字的名字和条目对不上字，只信排在最前的一条；没写季的找第一季。
#[test]
fn a_romanised_name_trusts_only_the_first_result() {
    let body = page(&[
        subject(10, "潮鳴りの駅", "潮声车站", "2024-04-06"),
        subject(12, "山の手紙", "山谷来信", "2023-01-01"),
    ]);
    let (result, request) = find(json!({ "title": "Shionari no Eki" }), "200 OK", &body);
    let answer = result.expect("answer");
    assert_eq!(answer["candidates"].as_array().map(Vec::len), Some(1));
    assert_eq!(answer["candidates"][0]["confidence"], 0.5);
    assert!(request.contains("\"keyword\":\"Shionari no Eki\""));
    let (result, _) = find(json!({ "title": "别的名字" }), "200 OK", &body);
    assert_eq!(result, Ok(json!({ "status": "notFound" })));
}

#[test]
fn search_failures_are_told_apart() {
    let nobody = Endpoint::local("127.0.0.1:1".parse().expect("address"));
    let blank = json!({ "query": { "title": " ", "seasonTitle": "第二季" } });
    assert_eq!(
        search::search(&blank, &nobody),
        Ok(json!({ "status": "notFound" }))
    );
    let named = json!({ "query": { "title": "潮声车站" } });
    let answer = search::search(&named, &nobody).expect("answer");
    assert_eq!(answer["status"], "networkError");
    let ask = |status: &str, body: &str| find(json!({ "title": "潮声车站" }), status, body).0;
    assert_eq!(
        ask("429 Too Many Requests", ""),
        Ok(json!({ "status": "throttled", "retryAfterSeconds": null }))
    );
    assert_eq!(
        ask("200 OK", &page(&[])),
        Ok(json!({ "status": "notFound" }))
    );
    for body in ["<html>", "{}", "[]"] {
        assert!(ask("200 OK", body).expect_err(body).contains("读不懂"));
    }
    assert!(ask("500 Internal Server Error", "")
        .expect_err("500")
        .contains("500"));
}

/// 特典、OVA 不当成正片：带着说明搜，正片打折，也不拿第一季顶第二季。
#[test]
fn extras_do_not_pass_for_the_season_itself() {
    let body = page(&[
        subject(10, "潮鳴りの駅", "潮声车站", "2024-04-06"),
        subject(11, "潮鳴りの駅 第2期", "潮声车站 第二季", "2026-10-08"),
        subject(13, "潮鳴りの駅 OVA", "潮声车站 OVA", "2025-01-01"),
    ]);
    for (season, keyword, expected) in [
        ("OVA", "潮声车站 OVA", vec![("13", 1.0), ("10", 0.7)]),
        (
            "第二季 特典",
            "潮声车站 第二季 特典",
            vec![("11", 0.75), ("10", 0.52)],
        ),
    ] {
        let query = json!({ "title": "潮声车站", "seasonTitle": season });
        let (result, request) = find(query, "200 OK", &body);
        assert!(request.contains(&format!("\"keyword\":\"{keyword}\"")));
        let answer = result.expect("answer");
        let candidates = answer["candidates"].as_array().expect("candidates");
        let found = candidates.iter().map(|item| {
            let id = item["fields"]["bangumiId"].as_str().expect("id");
            (id, item["confidence"].as_f64().expect("confidence"))
        });
        assert_eq!(found.collect::<Vec<_>>(), expected, "{season}");
    }
}
