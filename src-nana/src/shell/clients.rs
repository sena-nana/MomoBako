//! 连着的程序：谁配过对、能做什么、上次什么时候用，和正开着的配对码。
//!
//! 名单在后端的服务目录里，这里只留一份读回来的。打开这一页、打开设置、后端说变了，都重读一次；
//! 出新码和断开的回答就是新的名单，不用再读。

use crate::backend::services::runtime::{ExternalClient, ExternalClientsSnapshot, ExternalScope};

use super::admin::AdminEffect;
use super::files::local_time;
use super::status::FailureSource;
use super::{ShellMessage, ShellViewModel};

/// 连着的程序的消息。
#[derive(Clone, Debug)]
pub enum ClientsMessage {
    Loaded {
        generation: u64,
        result: Result<ExternalClientsSnapshot, String>,
    },
    /// 出一串新的配对码。
    BeginPairing,
    CopyCode,
    Disconnect(String),
}

/// 交给系统服务的请求，回答都是整份名单。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ClientsRequest {
    Read,
    BeginPairing,
    Disconnect(String),
}

/// 读回来的名单。
#[derive(Clone, Debug, Default)]
pub struct ClientsState {
    snapshot: ExternalClientsSnapshot,
    /// 最近一次请求的编号。先发的后到时不拿旧的盖掉新的。
    generation: u64,
    effects: Vec<(u64, ClientsRequest)>,
}

impl ClientsState {
    fn request(&mut self, request: ClientsRequest) {
        self.generation += 1;
        self.effects.push((self.generation, request));
    }

    /// 重读一次名单。
    pub(crate) fn reload(&mut self) {
        self.request(ClientsRequest::Read);
    }

    pub(crate) fn take_effects(&mut self) -> Vec<(u64, ClientsRequest)> {
        std::mem::take(&mut self.effects)
    }

    /// 正开着的配对码。
    pub(crate) fn code(&self) -> Option<&str> {
        Some(self.snapshot.code.as_ref()?.code.as_str())
    }

    /// 设置页那一行的说明：旧扩展要更新时先说这个，否则说谁连着。
    pub(crate) fn summary(&self) -> String {
        if self.snapshot.extension_outdated {
            return "连接方式换了，浏览器扩展更新以后要重新连一次。".into();
        }
        let mut apps = Vec::new();
        for client in &self.snapshot.clients {
            if !apps.contains(&client.app.as_str()) {
                apps.push(client.app.as_str());
            }
        }
        if apps.is_empty() {
            "还没有程序连着。浏览器扩展连上以后能往库里收东西。".into()
        } else {
            format!("{} 能往库里收东西。", apps.join("、"))
        }
    }

    /// 页面上的各行，最近配对的在前。
    pub(crate) fn rows(&self, now: i64) -> Vec<ClientRow> {
        let clients = &self.snapshot.clients;
        let mut rows = clients
            .iter()
            .enumerate()
            .map(|(index, client)| {
                let same = |other: &&ExternalClient| {
                    other.browser_extension && client.browser_extension && other.app == client.app
                };
                ClientRow {
                    client_id: client.client_id.clone(),
                    name: name(client, clients[..index].iter().filter(same).count()),
                    can: abilities(&client.scopes),
                    used: format!("，{}", last_use(client, now)),
                }
            })
            .collect::<Vec<_>>();
        rows.reverse();
        rows
    }
}

/// 页面上的一行。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ClientRow {
    pub client_id: String,
    pub name: String,
    /// 「能」后面的字：「收东西」。
    pub can: String,
    /// 接着的字，带着前面的逗号：「，今天 11:20 收了 8 项」。
    pub used: String,
}

/// 「Chrome 里的 MomoBako 扩展」。同一个浏览器又连了一个，多半是另一个用户的。
fn name(client: &ExternalClient, earlier: usize) -> String {
    match (client.browser_extension, earlier) {
        (false, _) => client.app.clone(),
        (true, 0) => format!("{} 里的 MomoBako 扩展", client.app),
        (true, 1) => format!("{} 里另一个用户的扩展", client.app),
        (true, _) => format!("{} 里第 {} 个用户的扩展", client.app, earlier + 1),
    }
}

fn abilities(scopes: &[ExternalScope]) -> String {
    scopes
        .iter()
        .map(|scope| match scope {
            ExternalScope::Collect => "收东西",
            ExternalScope::Read => "查东西",
            ExternalScope::Modify => "改东西",
            ExternalScope::Delete => "删东西",
        })
        .collect::<Vec<_>>()
        .join("、")
}

/// 上次什么时候用：今天收过的写收了几项，今天只是连过的写用过，更早的写从哪天起没用过。
fn last_use(client: &ExternalClient, now: i64) -> String {
    let recent = |at: &str| local_time::format_recent(at, now);
    let is_today = |text: &String| text.starts_with("今天");
    let today = client
        .recent_collections
        .iter()
        .filter_map(|batch| {
            recent(&batch.at)
                .filter(is_today)
                .map(|at| (at, batch.count))
        })
        .collect::<Vec<_>>();
    if let Some((at, _)) = today.last() {
        let count = today.iter().map(|(_, count)| count).sum::<usize>();
        return format!("{at} 收了 {count} 项");
    }
    match client.last_used_at.as_deref().and_then(recent) {
        Some(at) if is_today(&at) => format!("{at} 用过"),
        Some(at) => format!("{at}以后没用过"),
        None => "还没用过".into(),
    }
}

/// 归约一条消息。
pub(crate) fn reduce(model: &mut ShellViewModel, message: ClientsMessage) {
    match message {
        ClientsMessage::Loaded { generation, result } => match result {
            Ok(snapshot) if generation == model.clients.generation => {
                model.clients.snapshot = snapshot;
            }
            Ok(_) => {}
            Err(error) => {
                eprintln!("Nana 连着的程序读取或修改失败：{error}");
                model
                    .status
                    .fail(FailureSource::Settings, format!("连着的程序：{error}"));
            }
        },
        ClientsMessage::BeginPairing => model.clients.request(ClientsRequest::BeginPairing),
        ClientsMessage::CopyCode => {
            if let Some(code) = model.clients.code() {
                let code = code.to_string();
                model.admin.push_effect(AdminEffect::CopyText(code));
            }
        }
        ClientsMessage::Disconnect(client_id) => {
            model.clients.request(ClientsRequest::Disconnect(client_id));
        }
    }
}

pub(crate) fn clients_message(message: ClientsMessage) -> ShellMessage {
    ShellMessage::Clients(message)
}

#[cfg(test)]
mod tests;
