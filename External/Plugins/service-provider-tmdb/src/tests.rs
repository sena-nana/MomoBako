//! 对着本机假服务端测一整次查询：电影、剧集、换名字和年份再搜、限流、断网、密钥和看不懂的应答。
//! 应答照 TMDB v3 的形状写，内容是编的。

use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpListener},
    sync::{Arc, Mutex},
    thread,
};

use super::*;

/// 假服务端：按网址里的一段认，逐条比，头一条对上的就答。交回地址和收到的请求。
fn serve(answers: Vec<(&'static str, Vec<u8>)>) -> (SocketAddr, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let address = listener.local_addr().expect("address");
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.expect("accept");
            let mut request = Vec::new();
            let mut buffer = [0; 4096];
            while !request.windows(4).any(|part| part == b"\r\n\r\n") {
                let read = stream.read(&mut buffer).expect("request");
                assert!(read > 0, "请求没有发完");
                request.extend_from_slice(&buffer[..read]);
            }
            let request = String::from_utf8(request).expect("request text");
            let line = request.lines().next().expect("request line").to_string();
            log.lock().expect("log").push(request);
            let answer = answers.iter().find(|(part, _)| line.contains(part));
            let nothing = http("404 Not Found", "", "{}");
            // 客户端嫌应答太大时会先断开，写不完不算错。
            let _ = stream.write_all(answer.map_or(&nothing, |(_, answer)| answer));
        }
    });
    (address, seen)
}

fn http(status: &str, headers: &str, body: &str) -> Vec<u8> {
    format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n{body}",
        body.len()
    )
    .into_bytes()
}

fn ok(body: &str) -> Vec<u8> {
    http("200 OK", "", body)
}

fn service(address: SocketAddr, key: &str) -> Service {
    let key = Key::read(key).expect("key");
    Service::new(Endpoint::local(address), key).expect("service")
}

/// 查一次，交回结果和发过的请求行。
fn ask(
    wanted: Value,
    answers: Vec<(&'static str, Vec<u8>)>,
) -> (Result<Value, String>, Vec<String>) {
    let (address, seen) = serve(answers);
    let result = search(wanted, &service(address, "abc123"));
    let seen = seen.lock().expect("log");
    let lines = seen.iter().filter_map(|request| request.lines().next());
    (result, lines.map(str::to_string).collect())
}

const MOVIES: &str = include_str!("tests/search-movie.json");
const SHOWS: &str = include_str!("tests/search-tv.json");
const SEASON: &str = include_str!("tests/season.json");
const EMPTY: &str = r#"{"page":1,"results":[],"total_pages":1,"total_results":0}"#;

fn film() -> Value {
    json!({ "query": { "title": "静港", "originalTitle": "The Quiet Harbor", "year": 2019 }, "match": {} })
}

fn episode() -> Value {
    json!({
        "query": { "title": "灯塔", "originalTitle": "Lighthouse", "year": 2023, "seasonNumber": 2 },
        "match": { "episodeNumber": 3 }
    })
}

#[test]
fn a_film_becomes_ranked_candidates() {
    let (result, lines) = ask(film(), vec![("/search/movie", ok(MOVIES))]);
    let answer = result.expect("answer");
    assert_eq!(answer["status"], "found");
    let candidates = answer["candidates"].as_array().expect("candidates");
    assert_eq!(candidates[0]["confidence"], 1.0);
    assert_eq!(
        candidates[0]["fields"],
        json!({
            "title": "静港", "originalTitle": "The Quiet Harbor", "year": 2019,
            "releaseDate": "2019-04-12", "cover": "https://image.tmdb.org/t/p/w780/quiet.jpg",
            "sourceUrl": "https://www.themoviedb.org/movie/101"
        })
    );
    // 同名的重拍排在后面，没有海报也没有日期；名字不沾边的不要。
    assert_eq!(candidates.len(), 2, "{candidates:?}");
    assert_eq!(candidates[1]["confidence"], 0.7);
    assert_eq!(
        candidates[1]["fields"],
        json!({ "title": "静港", "originalTitle": "静港", "sourceUrl": "https://www.themoviedb.org/movie/102" })
    );

    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].starts_with("GET /3/search/movie?language=zh-CN&query=%E9%9D%99%E6%B8%AF"));
    assert!(lines[0].contains("&include_adult=false&year=2019&api_key=abc123 "));
}

/// 带年份、带标题都搜不到时，再不带年份、换原名搜；像的就停。
#[test]
fn a_film_is_searched_again_without_the_year_and_by_its_original_title() {
    let (result, lines) = ask(
        film(),
        vec![
            ("query=%E9%9D%99", ok(EMPTY)),
            ("&year=2019", ok(EMPTY)),
            ("query=The+Quiet+Harbor", ok(MOVIES)),
        ],
    );
    assert_eq!(result.expect("answer")["status"], "found");
    let years = lines.iter().map(|line| line.contains("&year="));
    assert_eq!(years.collect::<Vec<_>>(), [true, false, true, false]);
}

/// 只有别名对得上的，应答里看不出来：排在最前、年份也对的留着。
#[test]
fn an_alias_is_trusted_only_for_the_first_result_of_the_right_year() {
    let wanted = |year: u32| json!({ "query": { "title": "雾海孤灯", "year": year } });
    let (result, _) = ask(wanted(2019), vec![("/search/movie", ok(MOVIES))]);
    let answer = result.expect("answer");
    let candidates = answer["candidates"].as_array().expect("candidates");
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0]["confidence"], 0.65);
    let (result, _) = ask(wanted(2001), vec![("/search/movie", ok(MOVIES))]);
    assert_eq!(result, Ok(json!({ "status": "notFound" })));
}

#[test]
fn an_episode_gets_its_season_and_its_own_title() {
    let (address, seen) = serve(vec![
        ("/search/tv", ok(SHOWS)),
        ("/tv/201/season/2", ok(SEASON)),
    ]);
    let answer = search(episode(), &service(address, "abc123")).expect("answer");
    let candidates = answer["candidates"].as_array().expect("candidates");
    // 第一季早两年播，名字全对。
    assert_eq!(candidates[0]["confidence"], 0.94);
    assert_eq!(
        candidates[0]["fields"],
        json!({
            "title": "灯塔", "originalTitle": "Lighthouse", "year": 2023, "seasonNumber": 2,
            "episodeTitle": "潮水退了", "releaseDate": "2023-03-17",
            "cover": "https://image.tmdb.org/t/p/w780/season2.jpg",
            "sourceUrl": "https://www.themoviedb.org/tv/201/season/2/episode/3"
        })
    );
    // 另一部同名的剧没有第二季。
    assert_eq!(candidates[1]["confidence"], 0.73);
    let other = &candidates[1]["fields"];
    assert_eq!(other["sourceUrl"], "https://www.themoviedb.org/tv/202");
    assert!(other.get("seasonNumber").is_none());

    // 集数只在本机比；同一季的下一集不再搜，也不再要集目录。
    let mut next = episode();
    next["match"]["episodeNumber"] = json!("4");
    let answer = search(next, &service(address, "abc123")).expect("answer");
    let fields = &answer["candidates"][0]["fields"];
    assert!(fields.get("episodeTitle").is_none(), "「第 4 集」不算标题");
    assert_eq!(fields["releaseDate"], "2023-03-24");
    let seen = seen.lock().expect("log");
    let paths = seen
        .iter()
        .map(|request| request.split(['?', ' ']).nth(1).expect("path"));
    let kept = paths.filter(|path| !path.contains("/tv/202/"));
    assert_eq!(
        kept.collect::<Vec<_>>(),
        ["/3/search/tv", "/3/tv/201/season/2"]
    );
    assert!(!seen[0].contains("year="), "剧的年份只在本机比");
}

#[test]
fn an_unlisted_episode_or_a_missing_season_number_still_finds_the_show() {
    let answers = || vec![("/search/tv", ok(SHOWS)), ("/tv/201/season/", ok(SEASON))];
    let mut late = episode();
    late["match"]["episodeNumber"] = json!(99);
    let answer = ask(late, answers()).0.expect("answer");
    assert_eq!(answer["candidates"][0]["confidence"], 0.85);
    let source = &answer["candidates"][0]["fields"]["sourceUrl"];
    assert_eq!(source, "https://www.themoviedb.org/tv/201/season/2");

    let wanted = json!({ "query": { "title": "灯塔" }, "match": { "episodeNumber": 3 } });
    let (result, lines) = ask(wanted, answers());
    let answer = result.expect("answer");
    assert_eq!(answer["candidates"][0]["fields"]["seasonNumber"], 1);
    assert!(
        lines.iter().any(|line| line.contains("/tv/201/season/1?")),
        "{lines:?}"
    );
}

#[test]
fn no_result_is_not_an_error() {
    let (result, _) = ask(film(), vec![("/search/movie", ok(EMPTY))]);
    assert_eq!(result, Ok(json!({ "status": "notFound" })));
    // 没有标题时不联网。
    for title in ["", "???"] {
        let (result, lines) = ask(json!({ "query": { "title": title } }), Vec::new());
        assert_eq!(result, Ok(json!({ "status": "notFound" })));
        assert!(lines.is_empty());
    }
}

/// 短的密钥写在网址里，长的写在请求头里；没填、不对和被限流各有各的说法。
#[test]
fn keys_are_sent_the_way_tmdb_wants_and_never_shown() {
    let (address, seen) = serve(vec![("/search/movie", ok(EMPTY))]);
    let token = "eyJhbGciOi.eyJhdWQi.c2ln";
    search(film(), &service(address, &format!(" {token}\n"))).expect("answer");
    let request = seen.lock().expect("log")[0].to_lowercase();
    assert!(!request.contains("api_key"));
    assert!(request.contains(&format!("authorization: bearer {}", token.to_lowercase())));
    let agent = request.lines().find(|line| line.starts_with("user-agent:"));
    let agent = agent.expect("user agent");
    assert!(
        agent.contains("momobako/") && !agent.contains('@'),
        "{agent}"
    );

    let request = PluginCallEnvelope {
        method: "provider.searchCandidates".into(),
        payload: film(),
        runtime: Default::default(),
    };
    assert!(handle_call(request)
        .expect_err("no key")
        .contains("还没有填"));
    assert!(Key::read("abc 123").is_err());

    let refused = http("401 Unauthorized", "", "{}");
    let (result, _) = ask(film(), vec![("/search/movie", refused)]);
    let error = result.expect_err("refused");
    assert!(error.contains("不认这个密钥") && !error.contains("abc123"));
}

#[test]
fn throttling_carries_the_wait_the_service_asked_for() {
    let busy = http("429 Too Many Requests", "Retry-After: 7\r\n", "{}");
    let (result, _) = ask(film(), vec![("/search/movie", busy)]);
    let answer = json!({ "status": "throttled", "retryAfterSeconds": 7 });
    assert_eq!(result, Ok(answer));
}

/// 断网不带出网址里的密钥；集目录没要到时整个算没查成，不交半截的结果，免得宿主把它存一个月。
#[test]
fn a_dropped_connection_is_a_network_error() {
    let closed = TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .expect("address");
    let answer = search(film(), &service(closed, "abc123")).expect("answer");
    assert_eq!(answer["status"], "networkError");
    let message = answer["message"].as_str().expect("message");
    assert!(!message.contains("abc123") && !message.contains("query="));

    let mut cut = ok(SEASON);
    cut.truncate(200);
    let answers = vec![("/search/tv", ok(SHOWS)), ("/tv/201/season/2", cut)];
    let (result, _) = ask(episode(), answers);
    assert_eq!(result.expect("answer")["status"], "networkError");
}

#[test]
fn oversized_malformed_and_unexpected_answers_are_errors() {
    let huge = format!("{{\"results\":[],\"pad\":\"{}\"}}", "x".repeat(9 << 20));
    let (result, _) = ask(film(), vec![("/search/movie", ok(&huge))]);
    assert!(result.expect_err("too large").contains("太大"));
    for body in ["{\"results\":[{\"id\":", "<html></html>", "[]", "{}"] {
        let (result, _) = ask(film(), vec![("/search/movie", ok(body))]);
        assert!(result.expect_err("malformed").contains("读不懂"), "{body}");
    }
    let broken = http("500 Internal Server Error", "", "{}");
    let (result, _) = ask(film(), vec![("/search/movie", broken)]);
    assert!(result.expect_err("status").contains("500"));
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
