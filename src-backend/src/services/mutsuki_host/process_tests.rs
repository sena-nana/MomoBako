//! 进程插件的调用、硬时限和自动重启，全部用真实子进程。

use serde_json::json;

use super::super::test_plugin::{call_log, launch, logged, pid, policy};
use super::*;
use crate::services::plugin_error::{PROCESS_BACKOFF, RESPONSE_TOO_LARGE};

const LONG: Duration = Duration::from_secs(20);

fn supervisor(policy: ProcessPolicy) -> ProcessSupervisor {
    let supervisor = ProcessSupervisor::new(launch("main"), policy);
    supervisor.start().expect("fake plugin should start");
    supervisor
}

fn echo(supervisor: &ProcessSupervisor) -> u64 {
    pid(&supervisor
        .call(1, "echo", json!({}))
        .expect("echo should succeed"))
}

#[test]
fn a_crashed_plugin_restarts_without_replaying_the_call() {
    let plugin = supervisor(policy(LONG, 5));
    let first = echo(&plugin);
    assert_eq!(echo(&plugin), first, "正常时一直用同一个进程");
    let log = call_log("crash");
    let error = plugin
        .call(
            2,
            "work",
            json!({ "mode": "exit", "log": log, "tag": "crashed" }),
        )
        .unwrap_err();
    assert_eq!(error.code, PROCESS_EXITED);
    assert!(
        error.message.contains('3'),
        "要写明退出状态：{}",
        error.message
    );
    let second = echo(&plugin);
    assert_ne!(second, first, "下一次调用要重新拉起");
    assert_eq!(logged(&log), ["crashed"], "有副作用的调用不能重放");
}

#[test]
fn an_exit_while_idle_is_noticed_by_the_next_call() {
    let plugin = supervisor(policy(LONG, 5));
    let first = plugin
        .call(1, "work", json!({ "mode": "replyThenExit" }))
        .unwrap();
    // 等进程真正退出，走空闲退出这条路。
    let connection = lock(&plugin.state).connection.clone().unwrap();
    connection.finish();
    let second = echo(&plugin);
    assert_ne!(first["data"].as_u64(), Some(second));
}

#[test]
fn a_hard_timeout_ends_the_process_and_the_next_call_works() {
    let plugin = supervisor(policy(Duration::from_millis(400), 5));
    let first = echo(&plugin);
    let error = plugin
        .call(2, "work", json!({ "mode": "sleep", "ms": 60_000 }))
        .unwrap_err();
    assert_eq!(error.code, PROCESS_TIMEOUT);
    assert_ne!(echo(&plugin), first);
}

#[test]
fn queued_calls_fail_explicitly_and_are_never_sent() {
    let plugin = supervisor(policy(LONG, 5));
    let log = call_log("queue");
    thread::scope(|scope| {
        let running = scope.spawn(|| {
            plugin.call(
                1,
                "work",
                json!({ "mode": "sleep", "ms": 600, "then": "exit", "log": log, "tag": "running" }),
            )
        });
        while logged(&log).is_empty() {
            thread::sleep(Duration::from_millis(5));
        }
        let queued = scope.spawn(|| plugin.call(2, "work", json!({ "log": log, "tag": "queued" })));
        assert_eq!(running.join().unwrap().unwrap_err().code, PROCESS_EXITED);
        assert_eq!(
            queued.join().unwrap().unwrap_err().code,
            PROCESS_QUEUE_ABORTED
        );
    });
    assert_eq!(logged(&log), ["running"]);
    echo(&plugin);
}

#[test]
fn restarts_back_off_and_stop_at_the_limit() {
    let mut limits = policy(LONG, 2);
    limits.restart.backoff[1] = Duration::from_millis(300);
    let plugin = supervisor(limits);
    let crash = || {
        plugin
            .call(1, "work", json!({ "mode": "exit" }))
            .unwrap_err()
    };
    assert_eq!(crash().code, PROCESS_EXITED);
    assert_eq!(crash().code, PROCESS_EXITED, "第一次失败后马上能重启");
    let waiting = crash();
    assert_eq!(waiting.code, PROCESS_BACKOFF, "退避期内直接返回");
    assert_eq!(plugin.unavailable_error(), None, "退避期内不算不可用");
    thread::sleep(Duration::from_millis(350));
    assert_eq!(crash().code, PROCESS_EXITED);
    assert_eq!(crash().code, PROCESS_UNAVAILABLE);
    let reason = plugin
        .unavailable_error()
        .expect("超过上限要标为不可用")
        .message;
    assert!(
        reason.contains("3 次") && reason.contains("进程退出"),
        "{reason}"
    );
}

#[test]
fn a_mismatched_response_replaces_the_process() {
    let plugin = supervisor(policy(LONG, 5));
    let first = echo(&plugin);
    let error = plugin
        .call(2, "work", json!({ "mode": "wrongId" }))
        .unwrap_err();
    assert_eq!(error.code, PROCESS_INVALID_RESPONSE);
    assert_ne!(echo(&plugin), first);
}

/// 坏掉的一行后面还跟着真正的响应，留着进程会让下一次调用读到它。
#[test]
fn unparsable_responses_replace_the_process() {
    for mode in ["garbageFirst", "badUtf8First"] {
        let plugin = supervisor(policy(LONG, 5));
        let first = echo(&plugin);
        let error = plugin.call(2, "work", json!({ "mode": mode })).unwrap_err();
        assert_eq!(error.code, PROCESS_INVALID_RESPONSE, "{mode}");
        assert_ne!(echo(&plugin), first, "{mode}");
    }
}

#[test]
fn plugin_errors_and_oversized_responses_keep_the_process() {
    let mut limits = policy(LONG, 5);
    limits.max_response_bytes = Some(4096);
    let plugin = supervisor(limits);
    let first = echo(&plugin);
    let error = plugin
        .call(2, "work", json!({ "mode": "fail" }))
        .unwrap_err();
    assert_eq!(error.to_string(), "插件自己的原因", "插件写的原因原样交回");
    let error = plugin
        .call(3, "work", json!({ "mode": "big", "bytes": 3_000_000 }))
        .unwrap_err();
    assert_eq!(error.code, RESPONSE_TOO_LARGE);
    assert_eq!(echo(&plugin), first);
}

#[test]
fn a_plugin_that_does_not_read_its_input_still_times_out() {
    let plugin = supervisor(policy(Duration::from_millis(400), 5));
    thread::scope(|scope| {
        let first = scope.spawn(|| {
            plugin.call(
                1,
                "work",
                json!({ "mode": "sleep", "ms": 60_000, "pad": "x".repeat(4_000_000) }),
            )
        });
        assert_eq!(first.join().unwrap().unwrap_err().code, PROCESS_TIMEOUT);
    });
}

#[test]
fn a_closed_plugin_does_not_come_back() {
    let plugin = supervisor(policy(LONG, 5));
    plugin.terminate();
    assert_eq!(
        plugin.call(1, "echo", json!({})).unwrap_err().code,
        PLUGIN_UNAVAILABLE
    );
}

#[test]
fn response_lines_are_bounded_and_the_stream_stays_aligned() {
    let mut reader = BufReader::with_capacity(4, "abcdefgh\nxy\nlast".as_bytes());
    let mut next = || read_response_line(&mut reader, Some(4));
    assert_eq!(next(), Some(ResponseLine::TooLarge));
    assert_eq!(next(), Some(ResponseLine::Text("xy".into())));
    assert_eq!(next(), Some(ResponseLine::Text("last".into())));
    assert_eq!(next(), None);
}
