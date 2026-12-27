//! 连着的程序：行上写什么、配对码的出现和收起、旧结果不盖新的。

use super::*;
use crate::backend::services::host_events::HostEvent;
use crate::backend::services::runtime::{ExternalCollection, PairingCode};
use crate::shell::WorkspacePanel;
use crate::shell::host_events::HostMessage;

/// 取 UTC 的正午：别处的时间没写时区、按当地时间读，差十一个小时以内的时区里这一刻都还是同一天。
const NOW: &str = "2026-12-23T12:00:00";

fn now() -> i64 {
    local_time::parse_epoch_seconds(NOW).expect("now")
}

fn client(id: &str, app: &str) -> ExternalClient {
    ExternalClient {
        client_id: id.into(),
        app: app.into(),
        browser_extension: true,
        scopes: vec![ExternalScope::Collect],
        paired_at: "2026-10-01T08:00:00".into(),
        last_used_at: None,
        recent_collections: Vec::new(),
    }
}

fn loaded(model: &mut ShellViewModel, snapshot: ExternalClientsSnapshot) {
    let generation = model.clients.generation;
    reduce(
        model,
        ClientsMessage::Loaded {
            generation,
            result: Ok(snapshot),
        },
    );
}

#[test]
fn rows_say_who_can_do_what_and_when() {
    let batch = |at: &str, count| ExternalCollection {
        at: at.into(),
        count,
    };
    let state = ClientsState {
        snapshot: ExternalClientsSnapshot {
            clients: vec![
                client("fresh", "Chrome"),
                ExternalClient {
                    last_used_at: Some("2026-10-02T08:00:00".into()),
                    ..client("old", "Edge")
                },
                ExternalClient {
                    last_used_at: Some("2026-12-23T11:20:00".into()),
                    recent_collections: vec![
                        batch("2026-12-22T23:30:00", 4),
                        batch("2026-12-23T09:00:00", 3),
                        batch("2026-12-23T11:20:00", 5),
                    ],
                    ..client("busy", "Chrome")
                },
                ExternalClient {
                    browser_extension: false,
                    last_used_at: Some("2026-12-23T11:30:00".into()),
                    ..client("native", "收图脚本")
                },
            ],
            ..Default::default()
        },
        ..Default::default()
    };
    let said = state
        .rows(now())
        .iter()
        .map(|row| format!("{}：能{}{}", row.name, row.can, row.used))
        .collect::<Vec<_>>();
    assert_eq!(
        said,
        [
            "收图脚本：能收东西，今天 11:30 用过",
            "Chrome 里另一个用户的扩展：能收东西，今天 11:20 收了 8 项",
            "Edge 里的 MomoBako 扩展：能收东西，10 月 2 日以后没用过",
            "Chrome 里的 MomoBako 扩展：能收东西，还没用过",
        ]
    );
}

#[test]
fn a_code_can_be_made_copied_and_goes_away_once_used() {
    let mut model = ShellViewModel::default();
    model.reduce(ShellMessage::SetWorkspacePanel(WorkspacePanel::Clients));
    model.reduce(clients_message(ClientsMessage::CopyCode));
    assert!(model.admin.take_effects().is_empty(), "没有码就没得复制");
    model.reduce(clients_message(ClientsMessage::BeginPairing));
    let requests = model.clients.take_effects();
    assert_eq!(
        requests.iter().map(|(_, one)| one).collect::<Vec<_>>(),
        [&ClientsRequest::Read, &ClientsRequest::BeginPairing]
    );
    let code = ExternalClientsSnapshot {
        code: Some(PairingCode {
            code: "momo-1".into(),
            expires_at: NOW.into(),
        }),
        ..Default::default()
    };
    loaded(&mut model, code.clone());
    assert!(!model.clients.copied());
    model.reduce(clients_message(ClientsMessage::CopyCode));
    assert!(model.clients.copied());
    assert!(matches!(
        model.admin.take_effects().as_slice(),
        [AdminEffect::CopyText(text)] if text == "momo-1"
    ));
    // 换了新码，「已复制」变回来；剪贴板写不进去也不算复制过。
    model.reduce(clients_message(ClientsMessage::BeginPairing));
    model.clients.take_effects();
    let mut renewed = code;
    renewed.code.as_mut().expect("code").code = "momo-2".into();
    loaded(&mut model, renewed);
    assert!(!model.clients.copied());
    model.reduce(clients_message(ClientsMessage::CopyCode));
    model.clients.copy_failed();
    assert!(!model.clients.copied());
    // 扩展连上了：后端说变了，重读，码收起。
    model.reduce(ShellMessage::Host(HostMessage::from_event(
        HostEvent::ExternalClientsChanged,
    )));
    assert_eq!(model.clients.take_effects()[0].1, ClientsRequest::Read);
    loaded(
        &mut model,
        ExternalClientsSnapshot {
            clients: vec![client("one", "Chrome")],
            ..Default::default()
        },
    );
    assert!(model.clients.code().is_none());
    assert_eq!(model.clients.summary(), "Chrome 能往库里收东西。");
}

#[test]
fn a_late_answer_does_not_undo_a_disconnect() {
    let mut model = ShellViewModel::default();
    model.clients.reload();
    let stale = model.clients.generation;
    model.reduce(clients_message(ClientsMessage::Disconnect("one".into())));
    loaded(&mut model, ExternalClientsSnapshot::default());
    model.reduce(clients_message(ClientsMessage::Loaded {
        generation: stale,
        result: Ok(ExternalClientsSnapshot {
            clients: vec![client("one", "Chrome")],
            ..Default::default()
        }),
    }));
    assert!(model.clients.rows(now()).is_empty());
    let failed = ClientsMessage::Loaded {
        generation: stale,
        result: Err("名单写不进去".into()),
    };
    model.reduce(clients_message(failed));
    let failure = model.status.failure().expect("failure shown");
    assert_eq!(failure.message, "连着的程序：名单写不进去");
}

/// 出码以后后端说变了、又重读一次：出码的回答先到后到都要采用，最后再读一次定下来。
#[test]
fn a_later_read_does_not_swallow_the_answer_of_an_action() {
    let code = ExternalClientsSnapshot {
        code: Some(PairingCode {
            code: "momo-1".into(),
            expires_at: NOW.into(),
        }),
        ..Default::default()
    };
    for read_first in [true, false] {
        let mut model = ShellViewModel::default();
        model.reduce(clients_message(ClientsMessage::BeginPairing));
        model.clients.reload();
        let sent = model.clients.take_effects();
        let mut answers = [(sent[0].0, code.clone()), (sent[1].0, Default::default())];
        if read_first {
            answers.reverse();
        }
        for (generation, snapshot) in answers {
            model.reduce(clients_message(ClientsMessage::Loaded {
                generation,
                result: Ok(snapshot),
            }));
        }
        assert_eq!(model.clients.code(), Some("momo-1"));
        let again = model.clients.take_effects();
        assert!(matches!(again.as_slice(), [(_, ClientsRequest::Read)]));
    }
}

#[test]
fn the_page_says_why_nothing_new_can_connect() {
    let mut model = ShellViewModel::default();
    assert!(model.clients.blocked().is_none());
    for (service, said) in [
        (ExternalService::OtherInstance, "另一个"),
        (ExternalService::Unavailable, "端口"),
    ] {
        model.clients.reload();
        loaded(
            &mut model,
            ExternalClientsSnapshot {
                service,
                ..Default::default()
            },
        );
        assert!(
            model
                .clients
                .blocked()
                .is_some_and(|text| text.contains(said))
        );
    }
}

/// 名单读不出来时说清楚后果，照样能连新的。
#[test]
fn an_unreadable_list_is_explained_and_can_be_started_over() {
    let mut model = ShellViewModel::default();
    let usual = model.clients.says();
    model.clients.reload();
    loaded(
        &mut model,
        ExternalClientsSnapshot {
            unreadable: true,
            ..Default::default()
        },
    );
    assert!(model.clients.blocked().is_none());
    assert_ne!(model.clients.says(), usual);
    assert!(model.clients.says().contains("重连"));
    assert!(model.clients.summary().contains("读不出来"));
}

/// 接外部程序的端口用不了时，开着的页面隔几秒重读一次；能用了、离开了这一页就不再读。
#[test]
fn an_open_page_reads_again_while_nothing_new_can_connect() {
    use crate::window_host::{next_timer_in_ms, run_timers};

    let mut model = ShellViewModel::default();
    model.reduce(ShellMessage::SetWorkspacePanel(WorkspacePanel::Clients));
    model.clients.take_effects();
    let with = |service| ExternalClientsSnapshot {
        service,
        ..Default::default()
    };
    loaded(&mut model, with(ExternalService::Unavailable));
    let due = next_timer_in_ms(&model).expect("a reread is due");
    run_timers(&mut model, due - 1);
    assert!(model.clients.take_effects().is_empty());
    run_timers(&mut model, 1);
    assert_eq!(model.clients.take_effects()[0].1, ClientsRequest::Read);
    assert_eq!(next_timer_in_ms(&model), None, "没回答以前不再读");

    // 读失败一次不停下，也不弹提示。
    let generation = model.clients.generation;
    let result = Err("数据库忙".into());
    reduce(&mut model, ClientsMessage::Loaded { generation, result });
    assert!(model.status.failure().is_none());
    let due = next_timer_in_ms(&model).expect("tried again");
    run_timers(&mut model, due);
    assert_eq!(model.clients.take_effects()[0].1, ClientsRequest::Read);

    loaded(&mut model, with(ExternalService::Unavailable));
    model.workspace.panel = WorkspacePanel::Files;
    assert_eq!(next_timer_in_ms(&model), None);
    model.workspace.panel = WorkspacePanel::Clients;
    model.clients.reload();
    loaded(&mut model, with(ExternalService::Listening));
    assert_eq!(next_timer_in_ms(&model), None);
}
