//! 「连着的程序」的对照场景：开着配对码、下面三个程序；名单读不出来；和一个都没有。名单是手写的后端应答，时间按固定的「现在」。

use crate::backend::services::runtime::{
    ExternalClient, ExternalClientsSnapshot, ExternalCollection, ExternalScope, ExternalService,
    PairingCode,
};

use super::super::clients::{ClientsMessage, clients_message};
use super::super::files::local_time::parse_epoch_seconds;
use super::super::{ShellMessage, ShellViewModel, WorkspacePanel};
use super::Scene;
use super::base_scene::Base;

/// 场景里的「现在」。
const NOW: &str = "2026-12-23T12:00:00Z";

pub(super) const SCENES: &[Scene] = &[
    ("clients", || page(connected())),
    ("clients-other", || {
        page(ExternalClientsSnapshot {
            service: ExternalService::OtherInstance,
            code: None,
            ..connected()
        })
    }),
    ("clients-copied", || {
        let mut model = page(connected());
        model.reduce(clients_message(ClientsMessage::CopyCode));
        model
    }),
    ("clients-unreadable", || {
        page(ExternalClientsSnapshot {
            unreadable: true,
            ..ExternalClientsSnapshot::default()
        })
    }),
    ("clients-empty", || page(ExternalClientsSnapshot::default())),
];

fn client(id: &str, app: &str, used: Option<&str>) -> ExternalClient {
    ExternalClient {
        client_id: id.into(),
        app: app.into(),
        browser_extension: true,
        scopes: vec![ExternalScope::Collect],
        paired_at: "2026-09-20T08:00:00Z".into(),
        last_used_at: used.map(Into::into),
        recent_collections: Vec::new(),
    }
}

/// 名单和一串开着的码。
fn connected() -> ExternalClientsSnapshot {
    let today = "2026-12-23T11:20:00Z";
    ExternalClientsSnapshot {
        service: ExternalService::Listening,
        clients: vec![
            client("chrome", "Chrome", None),
            client("edge", "Edge", Some("2026-10-02T09:00:00Z")),
            ExternalClient {
                recent_collections: vec![ExternalCollection {
                    at: today.into(),
                    count: 8,
                }],
                ..client("chrome-2", "Chrome", Some(today))
            },
        ],
        code: Some(PairingCode {
            code: "momo-7KQ2-9XDF-M4RW-C8TB-H3NV-6YPA-2J".into(),
            expires_at: "2026-12-23T12:10:00Z".into(),
        }),
        ..ExternalClientsSnapshot::default()
    }
}

fn page(snapshot: ExternalClientsSnapshot) -> ShellViewModel {
    let mut model = Base::default().model();
    model.continues.fix_now(parse_epoch_seconds(NOW));
    model.reduce(ShellMessage::SetWorkspacePanel(WorkspacePanel::Clients));
    for (generation, _) in model.clients.take_effects() {
        model.reduce(clients_message(ClientsMessage::Loaded {
            generation,
            result: Ok(snapshot.clone()),
        }));
    }
    model
}
