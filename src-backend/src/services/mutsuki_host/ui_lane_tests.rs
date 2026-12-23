//! 界面通道的时限、取消、隔离和进程内会话，进程部分用真实子进程。

use std::sync::atomic::AtomicUsize;

use serde_json::json;

use super::super::process::{ProcessPolicy, ProcessSupervisor};
use super::super::test_plugin::{call_log, launch, logged, pid, policy};
use super::*;
use crate::services::plugin_error::{PLUGIN_CALL_FAILED, PROCESS_UNAVAILABLE};

const LONG: Duration = Duration::from_secs(20);

fn process_lane(policy: ProcessPolicy) -> UiLane {
    UiLane::new(
        "user.fake".to_string(),
        4096,
        Box::new(move || UiBackend::Process {
            supervisor: Arc::new(ProcessSupervisor::new(launch("ui"), policy.clone())),
            next_request: 0,
        }),
    )
}

fn call(lane: &UiLane, payload: Value, limit: Duration) -> Result<Value, PluginCallError> {
    lane.call(
        "ui.data",
        payload,
        Instant::now() + limit,
        &PluginUiCancellation::new(),
    )
}

fn sleep(ms: u64) -> Value {
    json!({ "mode": "sleep", "ms": ms })
}

/// 等放弃的调用全部跑完。
fn settle(lane: &UiLane) {
    while !lane.shared.lock().abandoned.is_empty() {
        thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_timeout_returns_on_time_and_does_not_block_or_kill_anything() {
    let lane = process_lane(policy(LONG, 5));
    let first = pid(&call(&lane, json!({}), LONG).unwrap());
    let started = Instant::now();
    let error = call(&lane, sleep(1500), Duration::from_millis(150)).unwrap_err();
    assert_eq!(error.code, UI_TIMEOUT);
    assert!(started.elapsed() < Duration::from_millis(1000));

    let second = pid(&call(&lane, json!({}), LONG).unwrap());
    assert!(
        started.elapsed() < Duration::from_millis(1400),
        "后面的调用不能等前一个"
    );
    assert_ne!(second, first);

    settle(&lane);
    let original = lane.shared.lock().processes[0].clone();
    let alive = original.call(99, "echo", json!({})).unwrap();
    assert_eq!(pid(&alive), first, "超时不结束进程");
}

#[test]
fn cancelling_returns_at_once() {
    let lane = process_lane(policy(LONG, 5));
    call(&lane, json!({}), LONG).unwrap();
    let cancellation = PluginUiCancellation::new();
    let started = Instant::now();
    thread::scope(|scope| {
        let waiting =
            scope.spawn(|| lane.call("ui.data", sleep(1500), started + LONG, &cancellation));
        thread::sleep(Duration::from_millis(100));
        cancellation.cancel();
        assert_eq!(waiting.join().unwrap().unwrap_err().code, UI_CANCELLED);
    });
    assert!(started.elapsed() < Duration::from_millis(1000));
}

#[test]
fn both_workers_stuck_is_reported_as_busy_and_recovers() {
    let lane = process_lane(policy(LONG, 5));
    for _ in 0..2 {
        // 先确认执行单元已经起来，时限只花在插件上。
        call(&lane, json!({}), LONG).unwrap();
        let error = call(&lane, sleep(1500), Duration::from_millis(100)).unwrap_err();
        assert_eq!(error.code, UI_TIMEOUT);
    }
    let started = Instant::now();
    assert_eq!(call(&lane, json!({}), LONG).unwrap_err().code, UI_BUSY);
    assert!(
        started.elapsed() < Duration::from_millis(500),
        "忙要马上返回"
    );
    settle(&lane);
    call(&lane, json!({}), LONG).unwrap();
    assert_eq!(lane.shared.lock().workers, MAX_WORKERS);
}

#[test]
fn a_call_that_expires_in_the_queue_never_reaches_the_plugin() {
    let lane = process_lane(policy(LONG, 5));
    let log = call_log("expired");
    thread::scope(|scope| {
        let mut slow = sleep(800);
        slow["log"] = json!(log);
        slow["tag"] = json!("running");
        let running = scope.spawn(|| call(&lane, slow, LONG));
        while logged(&log).is_empty() {
            thread::sleep(Duration::from_millis(5));
        }
        let queued = json!({ "log": log, "tag": "queued" });
        let error = call(&lane, queued, Duration::from_millis(100)).unwrap_err();
        assert_eq!(error.code, UI_TIMEOUT);
        assert!(running.join().unwrap().is_ok());
    });
    call(&lane, json!({}), LONG).unwrap();
    assert_eq!(logged(&log), ["running"]);
}

#[test]
fn oversized_responses_are_refused() {
    let mut limits = policy(LONG, 5);
    limits.max_response_bytes = Some(8192);
    let lane = process_lane(limits);
    for bytes in [5_000, 200_000] {
        let error = call(&lane, json!({ "mode": "big", "bytes": bytes }), LONG).unwrap_err();
        assert_eq!(error.code, RESPONSE_TOO_LARGE, "{bytes}");
    }
    call(&lane, json!({}), LONG).unwrap();
}

#[test]
fn closing_the_lane_wakes_waiting_calls() {
    let lane = process_lane(policy(LONG, 5));
    let started = Instant::now();
    thread::scope(|scope| {
        let waiting = scope.spawn(|| call(&lane, sleep(60_000), LONG));
        thread::sleep(Duration::from_millis(100));
        lane.close();
        assert_eq!(
            waiting.join().unwrap().unwrap_err().code,
            PLUGIN_UNAVAILABLE
        );
    });
    assert!(started.elapsed() < Duration::from_secs(5));
}

/// 进程内会话：插件自己报错时留着会话，收发错位时弃用重开，次数过多就停。
#[test]
fn broken_sessions_are_replaced_until_the_limit() {
    let opened = Arc::new(AtomicUsize::new(0));
    let counter = opened.clone();
    let factory: SessionFactory = Arc::new(move || {
        counter.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(|method: &str, payload: Value| match method {
            "ui.data" => Ok(payload),
            other => Err(SessionFailure {
                error: PluginCallError::new(PLUGIN_CALL_FAILED, other),
                broken: other == "broken",
            }),
        }))
    });
    let restart = policy(LONG, 1).restart;
    let lane = UiLane::new(
        "bundled.fake".to_string(),
        4096,
        Box::new(move || {
            UiBackend::Session(SessionBackend::new(
                "bundled.fake".to_string(),
                factory.clone(),
                restart.clone(),
            ))
        }),
    );
    let send = |method: &str| {
        lane.call(
            method,
            json!({ "data": 1 }),
            Instant::now() + LONG,
            &PluginUiCancellation::new(),
        )
    };
    assert_eq!(send("ui.data").unwrap()["data"], 1);
    assert!(send("refused").is_err());
    assert!(send("ui.data").is_ok());
    assert_eq!(opened.load(Ordering::SeqCst), 1);
    assert!(send("broken").is_err());
    assert!(send("ui.data").is_ok());
    assert_eq!(opened.load(Ordering::SeqCst), 2);
    assert!(send("broken").is_err());
    assert_eq!(send("ui.data").unwrap_err().code, PROCESS_UNAVAILABLE);
}
