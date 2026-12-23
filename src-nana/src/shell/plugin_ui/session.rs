//! 开着的插件界面：预览、设置和工具页各开一个会话，向插件后端取数据、发事件。
//!
//! 每次归约以后 [`settle`] 按 ViewModel 算出现在该开哪几个界面，和已有的会话比：界面、资源库、素材都没变时
//! 沿用会话；素材内容或插件配置变了重新取数据，取到以前保留旧内容；换掉或离开时取消在途的调用、丢掉本地状态。
//! 响应按会话编号和请求编号认，对不上的丢弃。
//!
//! 本地状态由模板控件写在 [`LocalState`] 里，不进归约；取数据、发事件和保存设置时才读它。

use std::collections::BTreeMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use super::actions::{self, ActionsMessage};
use super::{LoadedUi, surface::SurfaceView};
use crate::backend::services::mutsuki_host::PluginUiCancellation;
use crate::backend::services::plugin_error::{self, PluginCallError};
use crate::backend::services::repository::{
    PluginUiAction, PluginUiCallKind, PluginUiCallRequest, PluginUiCallResponse, PluginUiDone,
    PluginUiEvent,
};
use crate::shell::files::{FileContext, FileRow, FilesMessage};
use crate::shell::listening_progress::PROGRESS_KEYS;
use crate::shell::view_part_primary::RouteKey;
use crate::shell::{InspectMessage, ShellMessage, ShellViewModel, admin, kind_view};

/// 界面开在哪里。
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::shell) enum UiPlace {
    Preview,
    /// 只看一种类型时的内容区。
    View,
    Settings,
    /// 工具页里的一块，按界面的指纹分。
    Tool(u64),
}

/// 一个界面的本地状态，界面和归约共用一份。
#[derive(Clone, Debug)]
pub(in crate::shell) struct LocalState(Arc<Mutex<Arc<Value>>>);

impl LocalState {
    fn new(state: Arc<Value>) -> Self {
        Self(Arc::new(Mutex::new(state)))
    }

    pub(super) fn get(&self) -> Arc<Value> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub(super) fn set(&self, state: Arc<Value>) {
        *self
            .0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = state;
    }
}

/// 界面上方的一行说明：调用失败，或者点了却做不到。
#[derive(Clone, Debug, PartialEq)]
pub(in crate::shell) struct Notice {
    pub text: String,
    /// 能重新取数据。
    pub retry: bool,
}

impl Notice {
    pub(super) fn new(text: impl Into<String>, retry: bool) -> Self {
        Self {
            text: text.into(),
            retry,
        }
    }
}

/// 哪个界面：会话按编号认；详情里的块没有会话，按模板和素材认。
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::shell) struct Target {
    /// 界面的指纹。
    pub(super) ui: u64,
    pub(super) instance: Option<u64>,
    /// 详情里的块对着的素材。
    pub(super) asset_id: Option<String>,
}

impl Target {
    pub(super) fn session(ui: u64, instance: u64) -> Self {
        Self {
            ui,
            instance: Some(instance),
            asset_id: None,
        }
    }

    /// 详情里的块。
    pub(in crate::shell) fn block(ui: u64, asset_id: Option<String>) -> Self {
        Self {
            ui,
            instance: None,
            asset_id,
        }
    }
}

/// 模板发来的一个事件，和发它的界面。
#[derive(Clone, Debug)]
pub struct UiEvent {
    pub(super) target: Target,
    pub(super) name: String,
    pub(super) args: Vec<Value>,
    pub(super) state: Arc<Value>,
}

/// 一次调用是谁发的，响应回来时按它认。
#[derive(Clone, Debug)]
pub struct UiCall {
    pub(super) target: Target,
    pub(super) request: u64,
    pub(super) kind: PluginUiCallKind,
    pub(super) repo_id: String,
    pub(super) plugin_id: String,
    pub(super) plugin_name: String,
}

#[derive(Clone, Debug)]
pub enum PluginUiMessage {
    Event(UiEvent),
    Answered {
        call: UiCall,
        result: Result<PluginUiCallResponse, PluginCallError>,
    },
    /// 重新取数据。
    Refresh(u64),
    /// 把设置界面的草稿按 `settings.fields` 校验后写进配置。
    SaveSettings,
    /// 插件提出的改动，见 `plugin_ui/actions.rs`。
    Actions(ActionsMessage),
}

/// 交给宿主的插件界面请求。
#[derive(Clone, Debug)]
pub enum UiEffect {
    Call {
        call: UiCall,
        request: Box<PluginUiCallRequest>,
        cancellation: PluginUiCancellation,
    },
    Apply {
        repo_id: String,
        plugin_id: String,
        actions: Vec<PluginUiAction>,
    },
    Undo {
        repo_id: String,
        done: Vec<PluginUiDone>,
    },
}

/// 一个会话的身份。变了就换会话。
#[derive(Clone, Debug, PartialEq)]
struct Identity {
    ui: u64,
    repo_id: Option<String>,
    asset_id: Option<String>,
}

#[derive(Clone, Debug)]
struct Session {
    instance: u64,
    identity: Identity,
    repo_id: Option<String>,
    ui: Arc<LoadedUi>,
    /// 素材内容和配置的指纹，变了重新取数据。
    revision: u64,
    /// 宿主给的 `asset` 或 `config`。
    given: Arc<Value>,
    data: Value,
    /// `data` 是哪个请求带回的。更早发出的请求后到时不能盖掉它。
    data_from: u64,
    /// 交给模板的整份数据。
    shown: Arc<Value>,
    local: LocalState,
    /// 在途的取数据请求。
    loading: Option<(u64, PluginUiCancellation)>,
    /// 这个会话所有在途的事件一起取消。
    events: PluginUiCancellation,
}

/// 现在该开的一个界面。
struct Wanted {
    place: UiPlace,
    ui: Arc<LoadedUi>,
    identity: Identity,
    repo_id: Option<String>,
    revision: u64,
    given: Arc<Value>,
    state: Arc<Value>,
}

/// 详情里一块还没回来的事件，不再显示时一起取消。
#[derive(Clone, Debug, Default)]
struct BlockCalls {
    events: PluginUiCancellation,
    pending: usize,
}

/// 全部开着的插件界面。
#[derive(Clone, Debug, Default)]
pub(crate) struct UiSessions {
    open: BTreeMap<UiPlace, Session>,
    /// 会话和请求共用的编号。
    seq: u64,
    /// 详情里还有事件没回来的块。
    blocks: BTreeMap<Target, BlockCalls>,
    /// 界面上方的说明。
    notices: BTreeMap<Target, Notice>,
    pub(super) actions: actions::ActionsState,
    effects: Vec<UiEffect>,
}

impl UiSessions {
    pub(crate) fn take_effects(&mut self) -> Vec<UiEffect> {
        std::mem::take(&mut self.effects)
    }

    pub(super) fn push_effect(&mut self, effect: UiEffect) {
        self.effects.push(effect);
    }

    pub(super) fn note(&mut self, target: &Target, notice: Option<Notice>) {
        match notice {
            Some(notice) => {
                self.notices.insert(target.clone(), notice);
            }
            None => {
                self.notices.remove(target);
            }
        }
    }

    /// 这个界面上方的说明。
    pub(in crate::shell) fn notice(&self, target: &Target) -> Option<&Notice> {
        self.notices.get(target)
    }

    /// 这里开着的界面。
    pub(in crate::shell) fn surface(&self, place: &UiPlace) -> Option<SurfaceView> {
        self.open.get(place).map(|session| SurfaceView {
            instance: session.instance,
            ui: session.ui.clone(),
            data: session.shown.clone(),
            local: session.local.clone(),
            waiting: session.loading.is_some() && session.data.is_null(),
            notice: self.notice(&session.target()).cloned(),
        })
    }

    fn next(&mut self) -> u64 {
        self.seq += 1;
        self.seq
    }

    fn by_instance(&mut self, instance: u64) -> Option<&mut Session> {
        self.open
            .values_mut()
            .find(|session| session.instance == instance)
    }
}

impl Session {
    fn target(&self) -> Target {
        Target::session(self.ui.stamp, self.instance)
    }

    /// 给出去的取数据请求作废。
    fn stop_loading(&mut self) {
        if let Some((_, cancellation)) = self.loading.take() {
            cancellation.cancel();
        }
    }

    /// 宿主给视图的 `query`，也发给后端。
    fn query(&self) -> Option<Value> {
        self.given
            .get("query")
            .filter(|query| !query.is_null())
            .cloned()
    }

    fn close(mut self) {
        self.stop_loading();
        self.events.cancel();
    }

    fn compose(&mut self) {
        let mut shown = (*self.given).clone();
        shown["data"] = self.data.clone();
        if *self.shown != shown {
            self.shown = Arc::new(shown);
        }
    }
}

/// 归约以后：开该开的、关不该开的，内容变了的重新取数据。
pub(in crate::shell) fn settle(model: &mut ShellViewModel) {
    actions::settle(model);
    settle_blocks(model);
    if !model.admin.plugin_uis.has_surfaces() && model.plugin_ui.open.is_empty() {
        return;
    }
    let wanted = wanted(model);
    let sessions = &mut model.plugin_ui;
    let mut previous = std::mem::take(&mut sessions.open);
    let mut stale = Vec::new();
    for wanted in wanted {
        // 换了对象的留在 `previous` 里，下面一起关掉。
        let same = |session: &Session| session.identity == wanted.identity;
        let kept = previous
            .get(&wanted.place)
            .is_some_and(same)
            .then(|| previous.remove(&wanted.place))
            .flatten();
        let session = match kept {
            Some(mut session) => {
                if session.given != wanted.given {
                    session.given = wanted.given;
                    session.compose();
                }
                session.repo_id = wanted.repo_id;
                if session.revision != wanted.revision {
                    session.revision = wanted.revision;
                    stale.push(session.instance);
                }
                session
            }
            None => {
                let mut session = Session {
                    instance: sessions.next(),
                    identity: wanted.identity,
                    repo_id: wanted.repo_id,
                    ui: wanted.ui,
                    revision: wanted.revision,
                    given: wanted.given,
                    data: Value::Null,
                    data_from: 0,
                    shown: Arc::new(Value::Null),
                    local: LocalState::new(wanted.state),
                    loading: None,
                    events: PluginUiCancellation::new(),
                };
                session.compose();
                stale.push(session.instance);
                session
            }
        };
        sessions.open.insert(wanted.place, session);
    }
    for session in previous.into_values() {
        sessions.notices.remove(&session.target());
        session.close();
    }
    for instance in stale {
        fetch(model, instance);
    }
}

/// 详情里的块换了素材、换了模板或收起以后：没回来的事件取消，说明清掉。
fn settle_blocks(model: &mut ShellViewModel) {
    let sessions = &model.plugin_ui;
    let noted = |target: &Target| target.instance.is_none();
    if sessions.blocks.is_empty() && !sessions.notices.keys().any(noted) {
        return;
    }
    let shown = crate::shell::files_view::plugin_blocks(model);
    let sessions = &mut model.plugin_ui;
    sessions
        .notices
        .retain(|target, _| target.instance.is_some() || shown.contains(target));
    sessions.blocks.retain(|target, calls| {
        let kept = shown.contains(target);
        if !kept {
            calls.events.cancel();
        }
        kept
    });
}

/// 按 ViewModel 算出现在该开哪几个界面。
fn wanted(model: &ShellViewModel) -> Vec<Wanted> {
    let uis = &model.admin.plugin_uis;
    let repo_id = &model.workspace.active_repo_id;
    let mut wanted = Vec::new();
    let config = |plugin_id: &str| {
        model
            .admin
            .config_snapshots
            .get(plugin_id)
            .map(|snapshot| json!(snapshot.values))
            .unwrap_or_default()
    };
    if let Some((row, ui)) = previewed(model) {
        let overlay = model.files.detail_metadata(row.asset_id.as_deref());
        wanted.push(Wanted {
            place: UiPlace::Preview,
            identity: Identity {
                ui: ui.stamp,
                repo_id: repo_id.clone(),
                asset_id: row.asset_id.clone(),
            },
            repo_id: repo_id.clone(),
            revision: revision(&(
                content(&row.metadata),
                &row.tags,
                &row.path,
                config(&ui.plugin_id),
            )),
            given: uis.asset(&ui, row, overlay),
            state: ui.state.clone(),
            ui,
        });
    }
    if let Some((ui, query)) = kind_view::active(model) {
        wanted.push(viewed(model, ui, query, config));
    }
    let route = RouteKey::of(model);
    let extensions = route == RouteKey::Extensions;
    let page = admin::active_tool_page(model).filter(|_| extensions);
    let tools = page.map_or(&[][..], |page| uis.tools(&page.plugin_id, &page.id));
    for ui in tools {
        wanted.push(Wanted {
            place: UiPlace::Tool(ui.stamp),
            identity: Identity {
                ui: ui.stamp,
                repo_id: repo_id.clone(),
                asset_id: None,
            },
            repo_id: repo_id.clone(),
            revision: revision(&config(&ui.plugin_id)),
            given: Arc::new(json!({})),
            state: ui.state.clone(),
            ui: ui.clone(),
        });
    }
    let settings = model
        .admin
        .active_settings_plugin_id
        .as_ref()
        .filter(|plugin_id| {
            (extensions || route == RouteKey::Settings)
                && model.admin.config_snapshots.contains_key(*plugin_id)
        })
        .and_then(|plugin_id| uis.settings(plugin_id));
    if let Some(ui) = settings {
        let config = admin::settings_values(model, &ui.plugin_id);
        wanted.push(Wanted {
            place: UiPlace::Settings,
            // 设置不分资源库：换了资源库只重新取数据，填到一半的草稿留着。
            identity: Identity {
                ui: ui.stamp,
                repo_id: None,
                asset_id: None,
            },
            repo_id: repo_id.clone(),
            revision: revision(&(&config, repo_id)),
            state: draft_of(&ui.state, &config),
            given: Arc::new(json!({ "config": config })),
            ui: ui.clone(),
        });
    }
    wanted
}

/// 只看一种类型时的视图。查询在途时沿用开着的那一份，回来以后才换 `query`、重新取数据。
fn viewed(
    model: &ShellViewModel,
    ui: Arc<LoadedUi>,
    query: Option<Value>,
    config: impl Fn(&str) -> Value,
) -> Wanted {
    let repo_id = model.workspace.active_repo_id.clone();
    let identity = Identity {
        ui: ui.stamp,
        repo_id: repo_id.clone(),
        asset_id: None,
    };
    let open = model.plugin_ui.open.get(&UiPlace::View);
    let (revision, given) = match (query, open.filter(|open| open.identity == identity)) {
        (Some(query), _) => {
            // 只有取数据的界面才在意每个素材的内容。
            let ctx = FileContext::from_model(model);
            let rows = if ui.fetches {
                model.files.listed_rows(&ctx)
            } else {
                Vec::new()
            };
            let rows = rows
                .iter()
                .map(|row| (&row.path, &row.tags, content(&row.metadata)))
                .collect::<Vec<_>>();
            (
                revision(&(&query, rows, config(&ui.plugin_id))),
                Arc::new(json!({ "query": query })),
            )
        }
        (None, Some(open)) => (open.revision, open.given.clone()),
        (None, None) => (0, Arc::new(json!({ "query": null }))),
    };
    Wanted {
        place: UiPlace::View,
        identity,
        repo_id,
        revision,
        given,
        state: ui.state.clone(),
        ui,
    }
}

/// 正在全屏预览、而且有插件画预览的那一行。回收站和不在当前列表里的文件用宿主的预览。
fn previewed(model: &ShellViewModel) -> Option<(&FileRow, Arc<LoadedUi>)> {
    if !crate::shell::files_view::previewing(model) {
        return None;
    }
    let ctx = FileContext::from_model(model);
    let path = model.inspect.target_path.as_deref()?;
    let row = model
        .files
        .listed_rows(&ctx)
        .into_iter()
        .find(|row| row.path == path && !ctx.trash)?;
    let uis = &model.admin.plugin_uis;
    let ui = uis.preview(row.asset_kind.as_deref(), &model.player.preferences)?;
    Some((row, ui.clone()))
}

/// 素材的内容，不含播放进度：播放时进度隔几秒就存一次，不为它重新取数据。
fn content(metadata: &BTreeMap<String, Value>) -> Vec<(&String, &Value)> {
    metadata
        .iter()
        .filter(|(key, _)| !PROGRESS_KEYS.contains(&key.as_str()))
        .collect()
}

fn revision(value: &impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// 设置界面的草稿：和配置字段同名的状态从现在的配置值开始。
fn draft_of(state: &Value, config: &Value) -> Arc<Value> {
    let mut draft = state.clone();
    for (name, value) in draft.as_object_mut().into_iter().flatten() {
        if let Some(current) = config.get(name).filter(|value| !value.is_null()) {
            *value = current.clone();
        }
    }
    Arc::new(draft)
}

/// 给这个会话重新取数据，上一次没回来的取消。
fn fetch(model: &mut ShellViewModel, instance: u64) {
    let sessions = &mut model.plugin_ui;
    let request = sessions.next();
    let Some(session) = sessions.by_instance(instance) else {
        return;
    };
    session.stop_loading();
    if !session.ui.fetches {
        return;
    }
    let ui = session.ui.clone();
    let target = session.target();
    let Some(repo_id) = session.repo_id.clone() else {
        sessions.note(
            &target,
            Some(Notice::new("先打开一个资源库再用这个界面。", false)),
        );
        return;
    };
    let cancellation = PluginUiCancellation::new();
    session.loading = Some((request, cancellation.clone()));
    let asset_id = session.identity.asset_id.clone();
    let state = session.local.get();
    let query = session.query();
    let call = UiCall::new(&ui, target, request, PluginUiCallKind::Data, repo_id);
    let request = call.request(&ui, asset_id, query, &state, None);
    sessions.push_effect(UiEffect::Call {
        call,
        request: Box::new(request),
        cancellation,
    });
}

impl UiCall {
    fn new(
        ui: &LoadedUi,
        target: Target,
        request: u64,
        kind: PluginUiCallKind,
        repo_id: String,
    ) -> Self {
        Self {
            target,
            request,
            kind,
            repo_id,
            plugin_id: ui.plugin_id.clone(),
            plugin_name: ui.plugin_name.clone(),
        }
    }

    fn request(
        &self,
        ui: &LoadedUi,
        asset_id: Option<String>,
        query: Option<Value>,
        state: &Value,
        event: Option<PluginUiEvent>,
    ) -> PluginUiCallRequest {
        PluginUiCallRequest {
            plugin_id: self.plugin_id.clone(),
            kind: self.kind,
            repo_id: self.repo_id.clone(),
            ui_id: ui.id.clone(),
            instance_id: self.target.instance.map_or_else(
                || format!("inspector-{}", self.request),
                |instance| format!("ui-{instance}"),
            ),
            request_id: format!("request-{}", self.request),
            asset_id,
            query,
            state: state.clone(),
            event,
        }
    }
}

/// 插件界面的消息。
pub(in crate::shell) fn reduce(
    model: &mut ShellViewModel,
    message: PluginUiMessage,
) -> Option<ShellMessage> {
    match message {
        PluginUiMessage::Event(event) => return handle_event(model, event),
        PluginUiMessage::Answered { call, result } => answered(model, call, result),
        PluginUiMessage::Refresh(instance) => fetch(model, instance),
        PluginUiMessage::SaveSettings => save_settings(model),
        PluginUiMessage::Actions(message) => actions::reduce(model, message),
    }
    None
}

/// 内置事件由宿主处理，别的发给插件后端。界面已经关了的事件丢掉。
fn handle_event(model: &mut ShellViewModel, event: UiEvent) -> Option<ShellMessage> {
    let (ui, asset_id) = match event.target.instance {
        Some(instance) => {
            let Some(session) = model.plugin_ui.by_instance(instance) else {
                eprintln!("Nana 插件界面已经关了，忽略事件 {}", event.name);
                return None;
            };
            // 事件带着当时的状态。画面那边要到下一帧才写过来，等它就会用旧状态取数据。
            session.local.set(event.state.clone());
            (session.ui.clone(), session.identity.asset_id.clone())
        }
        None => {
            let Some(ui) = model.admin.plugin_uis.inspector_by_stamp(event.target.ui) else {
                eprintln!("Nana 插件界面已经换了，忽略事件 {}", event.name);
                return None;
            };
            (ui.clone(), event.target.asset_id.clone())
        }
    };
    let text = |at: usize| match event.args.get(at) {
        Some(Value::String(text)) => Some(text.clone()),
        Some(value @ (Value::Number(_) | Value::Bool(_))) => Some(value.to_string()),
        _ => None,
    };
    match event.name.as_str() {
        "open" | "play" | "select" => {
            let Some(path) = text(0).and_then(|asset_id| path_of(model, &asset_id)) else {
                eprintln!("Nana 插件 {} 要打开的素材不在当前列表", ui.plugin_id);
                let missing = Notice::new("这个素材不在当前列表里，打不开。", false);
                model.plugin_ui.note(&event.target, Some(missing));
                return None;
            };
            if event.name == "select" {
                return Some(ShellMessage::Files(FilesMessage::ActivateRow(path)));
            }
            // 打开音视频本来就会播放；已经开着的只要接着播。
            let shown = crate::shell::files_view::previewing(model)
                && model.inspect.target_path.as_deref() == Some(path.as_str());
            if event.name == "play" && shown {
                model.player.play_from_preview(&mut model.inspect);
                return None;
            }
            return Some(ShellMessage::Files(FilesMessage::OpenRow(path)));
        }
        "filter" => {
            let (Some(field), Some(value)) = (text(0), text(1)) else {
                eprintln!("Nana 插件 {} 的 filter 要有字段和值", ui.plugin_id);
                return None;
            };
            // 条件串按逗号和换行分开，值里带着的话会变成别的条件。
            if format!("{field}{value}").contains([',', '，', '\n', '=']) {
                eprintln!("Nana 插件 {} 的筛选条件写不进搜索：{field}", ui.plugin_id);
                return None;
            }
            return Some(ShellMessage::Inspect(InspectMessage::ApplyShortcut {
                metadata: format!("{field}={value}"),
                sort_field: String::new(),
                sort_direction: Default::default(),
            }));
        }
        "refresh" => {
            if let Some(instance) = event.target.instance {
                fetch(model, instance);
            }
            return None;
        }
        _ => {}
    }
    if !ui.handles_events {
        eprintln!("Nana 插件 {} 没有后端处理事件 {}", ui.plugin_id, event.name);
        return None;
    }
    let Some(repo_id) = model.workspace.active_repo_id.clone() else {
        eprintln!("Nana 没有打开资源库，插件事件 {} 不发", event.name);
        return None;
    };
    let sessions = &mut model.plugin_ui;
    let request = sessions.next();
    let query = event
        .target
        .instance
        .and_then(|instance| sessions.by_instance(instance)?.query());
    let cancellation = match event.target.instance {
        Some(instance) => sessions
            .by_instance(instance)
            .map(|session| session.events.clone())
            .unwrap_or_default(),
        None => {
            let calls = sessions.blocks.entry(event.target.clone()).or_default();
            calls.pending += 1;
            calls.events.clone()
        }
    };
    let kind = PluginUiCallKind::Event;
    let call = UiCall::new(&ui, event.target.clone(), request, kind, repo_id);
    let sent = PluginUiEvent {
        name: event.name,
        args: Value::Array(event.args),
    };
    let request = call.request(&ui, asset_id, query, &event.state, Some(sent));
    sessions.note(&event.target, None);
    sessions.push_effect(UiEffect::Call {
        call,
        request: Box::new(request),
        cancellation,
    });
    None
}

/// 当前列表里这个素材的路径。
fn path_of(model: &ShellViewModel, asset_id: &str) -> Option<String> {
    let ctx = FileContext::from_model(model);
    model
        .files
        .listed_rows(&ctx)
        .into_iter()
        .find(|row| row.asset_id.as_deref() == Some(asset_id))
        .map(|row| row.path.clone())
}

/// 插件的响应：过期的丢弃；带数据就换上，事件带回的改动请用户确认。
fn answered(
    model: &mut ShellViewModel,
    call: UiCall,
    result: Result<PluginUiCallResponse, PluginCallError>,
) {
    if model.workspace.active_repo_id.as_deref() != Some(call.repo_id.as_str()) {
        return;
    }
    let sessions = &mut model.plugin_ui;
    let fetched = call.kind == PluginUiCallKind::Data;
    if let Some(instance) = call.target.instance {
        let Some(session) = sessions.by_instance(instance) else {
            return;
        };
        if fetched {
            if session.loading.as_ref().map(|(request, _)| *request) != Some(call.request) {
                return;
            }
            session.loading = None;
        }
    } else {
        let Some(calls) = sessions.blocks.get_mut(&call.target) else {
            eprintln!("Nana 插件 {} 的这一块已经换了，响应丢弃", call.plugin_id);
            return;
        };
        calls.pending -= 1;
        if calls.pending == 0 {
            sessions.blocks.remove(&call.target);
        }
    }
    let response = match result {
        Ok(response) => response,
        Err(error) if error.code == plugin_error::UI_CANCELLED => return,
        Err(error) => {
            eprintln!(
                "Nana 插件 {} 的界面调用失败（{}）：{}",
                call.plugin_id, error.code, error.message
            );
            let notice = Notice::new(reason(&error), fetched);
            sessions.note(&call.target, Some(notice));
            return;
        }
    };
    let notice = response
        .error
        .as_ref()
        .map(|error| Notice::new(error.message.clone(), fetched));
    sessions.note(&call.target, notice);
    if let (Some(data), Some(instance)) = (response.data, call.target.instance) {
        let session = sessions.by_instance(instance);
        // 几个请求在途时谁后到不一定，只换上更晚发出的那个。
        if let Some(session) = session.filter(|session| session.data_from < call.request) {
            // 比它早发出的取数据结果不能再盖回去，晚发出的照常等。
            let loading = session.loading.as_ref();
            if loading.is_some_and(|(request, _)| *request < call.request) {
                session.stop_loading();
            }
            session.data_from = call.request;
            session.data = data;
            session.compose();
        }
    }
    if !fetched && !response.actions.is_empty() {
        actions::propose(model, &call, response.actions);
    }
}

/// 调用失败写给用户看的原因。
fn reason(error: &PluginCallError) -> String {
    match error.code.as_str() {
        plugin_error::UI_REPOSITORY_UNAVAILABLE => {
            "资源库还没准备好，先在应用里打开它，等重建或升级完成。".into()
        }
        plugin_error::UI_TIMEOUT => "插件 3 秒内没有回应。".into(),
        plugin_error::UI_BUSY => "插件还在处理上一次操作，稍后再试。".into(),
        _ => error.message.clone(),
    }
}

/// 设置界面的「保存」：草稿里和配置字段同名、又和现在不一样的值，全部校验通过才一起写。
fn save_settings(model: &mut ShellViewModel) {
    let Some(session) = model.plugin_ui.open.get(&UiPlace::Settings) else {
        eprintln!("Nana 插件设置界面没有开着，不保存");
        return;
    };
    let (plugin_id, draft) = (session.ui.plugin_id.clone(), session.local.get());
    admin::save_settings_draft(model, &plugin_id, &draft);
}

#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;
