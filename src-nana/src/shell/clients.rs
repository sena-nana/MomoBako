//! 连着的程序：谁配过对、能做什么、上次什么时候用，和正开着的配对码。
//!
//! 名单在后端的服务目录里，这里只留一份读回来的。打开这一页、打开设置、后端说变了，都重读一次，连不了新的
//! 时开着的页面还定时重读。出新码和断开的回答就是新的名单，一定采用；那之后又发过别的请求时，次序说不准，再读一次定下来。

use crate::backend::services::runtime::{
    ExternalClient, ExternalClientsSnapshot, ExternalScope, ExternalService,
};

use super::admin::AdminEffect;
use super::files::local_time;
use super::status::FailureSource;
use super::{ShellMessage, ShellViewModel};

/// 连不了新的时，开着的页面隔这么久重读一次。平时靠后端说变了，不定时读。
const REREAD_MS: u64 = 5_000;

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
    /// 最近一次请求的编号。先发的重读后到时，不拿旧的盖掉新的。
    generation: u64,
    /// 还没回答的出码和断开。
    acting: Vec<u64>,
    /// 采用过的出码和断开里最大的编号。
    acted: u64,
    /// 复制过的那串码。
    copied: Option<String>,
    effects: Vec<(u64, ClientsRequest)>,
    /// 离下一次定时重读还有多少毫秒，不用重读时为空。
    reread_in: Option<u64>,
    /// 正在路上的定时重读。没人点过什么，失败了只记下来、过会儿再读，不弹提示。
    timed: Option<u64>,
}

impl ClientsState {
    fn request(&mut self, request: ClientsRequest) {
        self.generation += 1;
        if request != ClientsRequest::Read {
            self.acting.push(self.generation);
        }
        self.effects.push((self.generation, request));
    }

    /// 重读一次名单。
    pub(crate) fn reload(&mut self) {
        self.reread_in = None;
        self.request(ClientsRequest::Read);
    }

    fn listening(&self) -> bool {
        self.snapshot.service == ExternalService::Listening
    }

    /// 离定时重读还有多久。
    pub(crate) fn due_in(&self) -> Option<u64> {
        self.reread_in
    }

    /// 走过 `step_ms`，到点就重读。
    pub(crate) fn tick(&mut self, step_ms: u64) {
        if let Some(left) = &mut self.reread_in {
            *left = left.saturating_sub(step_ms);
            if *left == 0 {
                self.reload();
                self.timed = Some(self.generation);
            }
        }
    }

    /// 是不是最近一次定时重读。
    fn is_timed(&self, generation: u64) -> bool {
        self.timed == Some(generation)
    }

    /// 收下一份回答。失败的把原因交回去。
    fn answer(
        &mut self,
        generation: u64,
        result: Result<ExternalClientsSnapshot, String>,
    ) -> Result<(), String> {
        let action = self.acting.iter().position(|one| *one == generation);
        if let Some(index) = action {
            self.acting.swap_remove(index);
        }
        let current = match action {
            Some(_) => generation > self.acted,
            None => generation == self.generation,
        };
        // 动作失败了，或者它以后还发过请求，手里的都不一定是最后的样子。
        if action.is_some() && (result.is_err() || generation != self.generation) {
            self.reload();
        }
        // 连不了新的时，这一次没读到也接着定时读。
        if result.is_err() && action.is_none() && current && !self.listening() {
            self.reread_in = Some(REREAD_MS);
        }
        let snapshot = result?;
        if current {
            self.reread_in = (snapshot.service != ExternalService::Listening).then_some(REREAD_MS);
            self.snapshot = snapshot;
            if action.is_some() {
                self.acted = generation;
            }
        }
        Ok(())
    }

    pub(crate) fn take_effects(&mut self) -> Vec<(u64, ClientsRequest)> {
        std::mem::take(&mut self.effects)
    }

    /// 正开着的配对码。
    pub(crate) fn code(&self) -> Option<&str> {
        Some(self.snapshot.code.as_ref()?.code.as_str())
    }

    /// 开着的这串码复制过没有。换了新码就又是没有。
    pub(crate) fn copied(&self) -> bool {
        self.copied.is_some() && self.copied.as_deref() == self.code()
    }

    /// 剪贴板没写进去，收回「已复制」。
    pub(crate) fn copy_failed(&mut self) {
        self.copied = None;
    }

    /// 现在连不了新的时为什么。
    pub(crate) fn blocked(&self) -> Option<&'static str> {
        match self.snapshot.service {
            ExternalService::Listening => None,
            ExternalService::OtherInstance => {
                Some("这些程序由另一个开着的 MomoBako 在管，要连新的到那个窗口里连。")
            }
            ExternalService::Unavailable => {
                Some("现在连不上：接外部程序的端口都用不了，能用了会自己接上。")
            }
        }
    }

    /// 标题下面那句话：连不了新的、名单读不出来时说原因，平时说谁能连。
    pub(crate) fn says(&self) -> &'static str {
        const UNREADABLE: &str =
            "名单读不出来，多半换过电脑或账号。连新的就从空名单开始，以前连的要重连。";
        self.blocked().unwrap_or(if self.snapshot.unreadable {
            UNREADABLE
        } else {
            "只有这台电脑上的程序能连，断开不影响收过的东西。"
        })
    }

    /// 设置页那一行的说明：旧扩展要更新时先说这个，否则说谁连着。
    pub(crate) fn summary(&self) -> String {
        if self.snapshot.unreadable {
            return "连着的程序的名单读不出来，以前连着的要重新连一次。".into();
        }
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
        ClientsMessage::Loaded { generation, result } => {
            let timed = model.clients.is_timed(generation);
            if let Err(error) = model.clients.answer(generation, result) {
                eprintln!("Nana 连着的程序读取或修改失败：{error}");
                if !timed {
                    model
                        .status
                        .fail(FailureSource::Settings, format!("连着的程序：{error}"));
                }
            }
        }
        ClientsMessage::BeginPairing => model.clients.request(ClientsRequest::BeginPairing),
        ClientsMessage::CopyCode => {
            if let Some(code) = model.clients.code() {
                let code = code.to_string();
                model.clients.copied = Some(code.clone());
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
