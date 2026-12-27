//! 把「连着的程序」的请求交给系统服务：读名单、出配对码、断开。回答都是整份名单，回到 `shell/clients.rs`。

use nana_ui::RuntimeProgramContext;

use crate::MomoBakoApplication;
use crate::dispatch::task_guard::spawn_service;
use crate::shell::ShellMessage;
use crate::shell::clients::{ClientsMessage, ClientsRequest, clients_message};

/// 执行归约留下的请求。
pub(crate) fn effects(
    app: &mut MomoBakoApplication,
    context: &RuntimeProgramContext<ShellMessage>,
) {
    for (generation, request) in app.shell.clients.take_effects() {
        let loaded = move |result| clients_message(ClientsMessage::Loaded { generation, result });
        spawn_service(
            app.services.as_ref(),
            context,
            "连着的程序",
            move |error| loaded(Err(error)),
            |services| {
                let system = services.system.clone();
                move || {
                    loaded(match request {
                        ClientsRequest::Read => system.external_clients(),
                        ClientsRequest::BeginPairing => system.begin_external_pairing(),
                        ClientsRequest::Disconnect(id) => system.disconnect_external_client(&id),
                    })
                }
            },
        );
    }
}
