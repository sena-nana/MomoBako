//! 主区块：主区外框常驻，里面用 `dynamic` 按 [`RouteKey`] 切换路由分支。
//!
//! 外框是白底 `Lg` 圆角的一层，只挂一次：有侧栏时它自己放进工作区的主区，主区独占时放进一层壳层底色
//! （第一次独占时挂，之后留着），底色当 AppShell 的 body。换排法只挪外框的位置，分支和里面的
//! 滚动都留着（[`PrimaryPart::hold_solo`]）。外框里只有一个结构块 `dynamic(route)`：每条路由的分支
//! 只在进入时建一次，之后同步只写它在 [`RouteSignals`] 里的信号。换路由时同步只把新路由写进键，
//! 下一次刷新 `dynamic` 换出新分支；外框、侧栏和浮层都不动。每个路由的入口函数在自己的 `route_*.rs`
//! 里，状态放进 [`RouteSignals`]。

use nana_ui::runtime::view::{AnyView, IntoView, Signal, css, dynamic, signal, widget};
use nana_ui::runtime::{
    AppContext, FrameworkError, LengthSpec, MountedView, MutationQueue, RadiusTier,
    RuntimeDocument, SemanticColorRole, StableNodeId, Stack,
};

use super::commands::keys_page::KeysSignals;
use super::duplicates::view::DuplicateSignals;
use super::hot::HotSignals;
use super::inspect_search_view::{SearchPanelSignals, SearchPanelView};
use super::operations::view::OperationSignals;
use super::remount_state;
use super::route_admin::AdminSignals;
use super::route_clients::ClientSignals;
use super::route_continue::ContinueSignals;
use super::route_empty::{EmptySignals, EmptyView};
use super::route_files::FilesRouteSignals;
use super::route_missing::MissingSignals;
use super::route_playlists::PlaylistRouteSignals;
use super::route_startup::{StartupSignals, StartupView};
use super::tags::page::TagsSignals;
use super::view_part::{BodyMode, PartCx, PartId, ShellPart, Swap, composing_under, first_root};
use super::{MainRegion, ShellPage, ShellViewModel, WorkspacePanel};

/// 主区显示哪一种页面：启动未就绪（含启动失败）只显示启动页；
/// 就绪后设置页和快捷键页走各自的路由，其余按区域和工作区面板分到首页的各个路由。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum RouteKey {
    /// 启动页和加载失败。
    Startup,
    /// 设置页。
    Settings,
    /// 快捷键页。
    Keys,
    /// 文件面板，含回收站、智能文件夹和文件预览。
    Files,
    /// 没看完、没听完、没读完的条目。
    Continue,
    /// 最近做过的事。
    Operations,
    /// 标签。
    Tags,
    /// 重复的。
    Duplicates,
    /// 有仓库时的搜索结果。
    Search,
    /// 还没有资源库时的搜索面板。
    EmptySearch,
    /// 播放集。
    Playlists,
    /// 系统日志，有仓库和还没有资源库时都在。
    Logs,
    /// 拓展，有仓库和还没有资源库时都在。
    Extensions,
    /// 连着的程序，有仓库和还没有资源库时都在。
    Clients,
    /// 仓库动作，有仓库和还没有资源库时都在。
    Actions,
    /// 资源库丢失。
    Missing,
    /// 还没有资源库。
    Empty,
}

impl RouteKey {
    /// 按 ViewModel 取当前路由。有仓库时按面板分：文件、回收站和智能文件夹是文件路由，其余面板各是
    /// 一条路由。还没有资源库时搜索、日志、拓展和动作照样是各自的路由（只有文件和播放集
    /// 面板要有仓库），其余面板是空库页。页面身份只区分设置页和快捷键页，其余的
    /// （播放集页、插件设置页、任务页）只给验收场景起名用。
    pub(crate) fn of(model: &ShellViewModel) -> Self {
        let panel = model.workspace.panel;
        match model.workspace.main_region() {
            MainRegion::Startup | MainRegion::LoadError => Self::Startup,
            _ if model.page == ShellPage::Keys => Self::Keys,
            _ if model.page.covers_workspace() => Self::Settings,
            MainRegion::MissingRepository => Self::Missing,
            MainRegion::EmptyRepository => match panel {
                WorkspacePanel::Search => Self::EmptySearch,
                WorkspacePanel::Logs => Self::Logs,
                WorkspacePanel::Extensions => Self::Extensions,
                WorkspacePanel::Clients => Self::Clients,
                WorkspacePanel::Actions => Self::Actions,
                WorkspacePanel::Files
                | WorkspacePanel::Trash
                | WorkspacePanel::Continue
                | WorkspacePanel::Operations
                | WorkspacePanel::Tags
                | WorkspacePanel::Duplicates
                | WorkspacePanel::SmartFolder
                | WorkspacePanel::Playlist => Self::Empty,
            },
            MainRegion::HasRepository => match panel {
                WorkspacePanel::Files | WorkspacePanel::Trash | WorkspacePanel::SmartFolder => {
                    Self::Files
                }
                WorkspacePanel::Continue => Self::Continue,
                WorkspacePanel::Operations => Self::Operations,
                WorkspacePanel::Tags => Self::Tags,
                WorkspacePanel::Duplicates => Self::Duplicates,
                WorkspacePanel::Playlist => Self::Playlists,
                WorkspacePanel::Logs => Self::Logs,
                WorkspacePanel::Extensions => Self::Extensions,
                WorkspacePanel::Clients => Self::Clients,
                WorkspacePanel::Actions => Self::Actions,
                WorkspacePanel::Search => Self::Search,
            },
        }
    }
}

/// 路由的分支。分支在刷新时由 `dynamic` 建，只读信号；热信号显式传进去。
fn route_view(route: RouteKey, signals: RouteSignals, hot: HotSignals) -> AnyView {
    match route {
        RouteKey::Startup => super::route_startup::view(signals.startup, hot),
        RouteKey::Missing => super::route_missing::view(signals.missing),
        RouteKey::Empty => super::route_empty::view(signals.empty),
        RouteKey::Search => super::route_search::view(signals.search),
        RouteKey::EmptySearch => super::route_search::empty_library(signals.search),
        RouteKey::Settings => super::route_settings::view(signals.admin),
        RouteKey::Logs => super::route_admin::logs(signals.admin),
        RouteKey::Extensions => super::route_admin::extensions(signals.admin),
        RouteKey::Actions => super::route_admin::actions(signals.admin),
        RouteKey::Clients => super::route_clients::view(signals.clients),
        RouteKey::Keys => super::commands::keys_page::view(signals.keys),
        RouteKey::Files => super::route_files::view(signals.files, hot),
        RouteKey::Continue => super::route_continue::view(signals.continues),
        RouteKey::Operations => super::operations::view::view(signals.operations),
        RouteKey::Tags => super::tags::page::view(signals.tags),
        RouteKey::Duplicates => super::duplicates::view::view(signals.duplicates),
        RouteKey::Playlists => super::route_playlists::view(signals.playlists, hot),
    }
}

/// 各路由的常驻信号，在骨架作用域里建，进出路由都不重建。
#[derive(Clone, Copy)]
pub(crate) struct RouteSignals {
    startup: StartupSignals,
    missing: MissingSignals,
    empty: EmptySignals,
    /// 搜索面板，有仓库和没有资源库的两条搜索路由共用。
    search: SearchPanelSignals,
    /// 设置、日志、拓展和动作页。
    admin: AdminSignals,
    keys: KeysSignals,
    files: FilesRouteSignals,
    continues: ContinueSignals,
    clients: ClientSignals,
    operations: OperationSignals,
    tags: TagsSignals,
    duplicates: DuplicateSignals,
    playlists: PlaylistRouteSignals,
}

impl RouteSignals {
    fn new(model: &ShellViewModel) -> Self {
        Self {
            startup: StartupSignals::new(model),
            missing: MissingSignals::new(model),
            empty: EmptySignals::new(model),
            search: SearchPanelSignals::new(),
            admin: AdminSignals::new(),
            keys: KeysSignals::new(model),
            files: FilesRouteSignals::new(model),
            continues: ContinueSignals::new(model),
            clients: ClientSignals::new(model),
            operations: OperationSignals::new(model),
            tags: TagsSignals::new(model),
            duplicates: DuplicateSignals::new(model),
            playlists: PlaylistRouteSignals::new(model),
        }
    }

    /// 只写当前路由的投影：别的路由进来之前会先写一次再建分支。
    fn write(&self, route: RouteKey, model: &ShellViewModel) {
        match route {
            RouteKey::Startup => self.startup.write(StartupView::project(model)),
            RouteKey::Missing => self.missing.write(model),
            RouteKey::Empty => self.empty.write(EmptyView::project(model)),
            RouteKey::Search | RouteKey::EmptySearch => {
                self.search.write(SearchPanelView::project(model))
            }
            RouteKey::Settings => self.admin.write_settings(model),
            RouteKey::Logs => self.admin.write_logs(model),
            RouteKey::Extensions => self.admin.write_extensions(model),
            RouteKey::Actions => self.admin.write_actions(model),
            RouteKey::Keys => self.keys.write(model),
            RouteKey::Files => self.files.write(model),
            RouteKey::Continue => self.continues.write(model),
            RouteKey::Clients => self.clients.write(model),
            RouteKey::Operations => self.operations.write(model),
            RouteKey::Tags => self.tags.write(model),
            RouteKey::Duplicates => self.duplicates.write(model),
            RouteKey::Playlists => self.playlists.write(model),
        }
    }
}

/// 主区块的常驻信号。
#[derive(Clone, Copy)]
pub(crate) struct PrimarySignals {
    /// `dynamic` 的键：现在要显示的路由。
    route: Signal<RouteKey>,
    routes: RouteSignals,
}

/// 路由容器在外框下的键。
const ROUTE_CONTAINER: &str = "primary-route";

/// 主区块。
pub(crate) struct PrimaryPart {
    signals: PrimarySignals,
    /// 外框的挂载：第一次挂载时建，之后换排法也不重建。
    stage: Option<MountedView>,
    /// 主区独占时包在外框外面的壳层底色：第一次独占时建，之后留着。
    solo: Option<MountedView>,
    /// 现在的排法，决定放进槽位的是外框还是壳层底色。
    mode: BodyMode,
    /// 最近写进键的路由。
    route: RouteKey,
}

impl ShellPart for PrimaryPart {
    const ID: PartId = PartId::Primary;
    type Signals = PrimarySignals;

    fn signals(model: &ShellViewModel) -> Self::Signals {
        PrimarySignals {
            route: signal(RouteKey::of(model)),
            routes: RouteSignals::new(model),
        }
    }

    fn new(signals: Self::Signals) -> Self {
        let route = signals.route.get_untracked();
        Self {
            signals,
            stage: None,
            solo: None,
            mode: BodyMode::Workbench,
            route,
        }
    }

    /// 放进槽位的根：有侧栏时是外框，主区独占时是包着外框的壳层底色。
    fn root(&self) -> Option<StableNodeId> {
        match self.mode {
            BodyMode::Workbench => first_root(self.stage.as_ref()),
            BodyMode::Solo => first_root(self.solo.as_ref()),
        }
    }

    /// 第一次挂载：挂外框和当前路由的分支，分支在外框挂载时同步建好。
    /// 之后排法变了：外框和分支都不重建，只在挪位置之前记下外框里的焦点、选区和滚动
    /// （外框离开工作区时会被停放，焦点随之清掉），交给调度方放好以后找回。
    fn mount(
        &mut self,
        cx: &mut PartCx<'_>,
        model: &ShellViewModel,
        mode: BodyMode,
    ) -> Result<Swap, FrameworkError> {
        self.mode = mode;
        let document_id = cx.document.document();
        if mode == BodyMode::Solo && self.solo.is_none() {
            self.solo = Some(
                cx.document
                    .context_mut()
                    .mount_view_detached(document_id, solo_frame)?,
            );
        }
        if let Some(stage) = &self.stage {
            let roots = stage.roots().to_vec();
            let kept = remount_state::capture(cx.document.context(), document_id, &roots);
            return Ok(Swap::restore(kept, roots));
        }
        let route = RouteKey::of(model);
        self.signals.routes.write(route, model);
        self.enter(cx, route);
        let (signals, hot) = (self.signals, cx.hot);
        self.stage = Some(
            cx.document
                .context_mut()
                .mount_view_detached(document_id, move || stage_frame(signals, hot))?,
        );
        Ok(Swap::default())
    }

    fn sync(&mut self, model: &ShellViewModel) {
        self.signals.routes.write(RouteKey::of(model), model);
    }

    fn needs_remount(&self, model: &ShellViewModel) -> bool {
        RouteKey::of(model) != self.route
    }

    /// 换路由：写新的键，分支在下一次刷新时换。
    fn remount(
        &mut self,
        cx: &mut PartCx<'_>,
        model: &ShellViewModel,
    ) -> Result<Swap, FrameworkError> {
        self.enter(cx, RouteKey::of(model));
        Ok(Swap::default())
    }

    fn composing(&self, document: &RuntimeDocument) -> bool {
        self.stage
            .as_ref()
            .is_some_and(|stage| composing_under(document, stage.roots()))
    }
}

impl PrimaryPart {
    /// 主区独占时把外框放进壳层底色。外框刚从工作区的主区挪出来（工作区已经把它停放）时还带着区域给它打的
    /// 样式和无障碍补丁，重新投影一次换回自己的。已经在底色里时什么都不做。调度方在工作区放下外框之后、
    /// 把底色放进 body 之前调。
    pub(crate) fn hold_solo(&self, context: &mut AppContext) -> Result<(), FrameworkError> {
        let (Some(stage), Some(solo)) = (
            first_root(self.stage.as_ref()),
            first_root(self.solo.as_ref()),
        ) else {
            eprintln!("Nana 主区独占时外框或壳层底色还没挂，跳过");
            return Ok(());
        };
        if context.world().parent_id(stage) == Some(solo) {
            return Ok(());
        }
        // 外框在工作区主区里时，工作区把区域布局盖在它身上；挪出来以后写回外框自己的样式。
        let mut mutations = MutationQueue::new();
        mutations.insert(solo, stage, None);
        mutations.set_style(stage, stage_frame_stack().node_style());
        context.commit_mutations(mutations)?;
        Ok(())
    }

    /// 进 `route`：把路由写进键。分支在外框挂载或下一次刷新时建出。
    fn enter(&mut self, cx: &mut PartCx<'_>, route: RouteKey) {
        self.signals.route.set(route);
        self.route = route;
        cx.stats.remounts += 1;
    }
}

/// 主区外框：白底 `Lg` 圆角。里面的路由容器占满外框，样式和 `Stack::fill_column(0)` 相同。
fn stage_frame(signals: PrimarySignals, hot: HotSignals) -> AnyView {
    let routes = dynamic(signals.route, move |route: &RouteKey| {
        route_view(*route, signals.routes, hot)
    })
    .key(ROUTE_CONTAINER)
    .css(css! { height: 100%; min-height: 0; flex-grow: 1; flex-shrink: 1; });
    widget(stage_frame_stack())
        .children((routes,))
        .key("workspace-body")
        .into_any()
}

/// 主区外框本身：挂载和挪出工作区时写回的是同一份样式。
fn stage_frame_stack() -> Stack {
    Stack::fill_column(0.0)
        .min_height(LengthSpec::Px(0.0))
        .surface(SemanticColorRole::Background)
        .radius(RadiusTier::Lg)
}

/// 主区独占时外框外面的壳层底色，圆角外露出 `--bg-elev`。外框由 [`PrimaryPart::hold_solo`] 放进来。
fn solo_frame() -> AnyView {
    widget(Stack::fill_column(0.0).surface(SemanticColorRole::Surface)).into_any()
}

#[cfg(test)]
mod tests;
