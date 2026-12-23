//! Plugin orchestration.

use crate::services::mutsuki_host::PluginUiCancellation;
use crate::services::plugin_error::PluginCallError;
use crate::services::repository::{
    ApiDesignSnapshot, PlaylistPlayerContribution, PluginCallRequest, PluginCallResult,
    PluginConfigDeleteRequest, PluginConfigSetRequest, PluginConfigSnapshot,
    PluginConfigUpdateRequest, PluginDataDirectoryResponse, PluginEnabledRequest,
    PluginHookExecutionListRequest, PluginHookExecutionListResponse, PluginInstallRequest,
    PluginManifest, PluginMutationResponse, PluginUiAction, PluginUiActionsResult, PluginUiBundle,
    PluginUiCallRequest, PluginUiCallResponse, PluginUiDone,
};
use crate::services::runtime::RepositoryRuntime;

#[derive(Clone)]
pub struct PluginService {
    runtime: RepositoryRuntime,
}

impl PluginService {
    pub fn new(runtime: RepositoryRuntime) -> Self {
        Self { runtime }
    }

    pub fn call_plugin(&self, request: PluginCallRequest) -> Result<PluginCallResult, String> {
        self.runtime.read(move |state| state.call_plugin(request))
    }

    /// 发一次插件界面调用（`ui.data` 或 `ui.event`），阻塞到有结果、超时或取消为止，要在后台线程里调。
    /// 界面离开或换了素材时对 `cancellation` 的克隆调 `cancel`。
    pub fn call_plugin_ui(
        &self,
        request: PluginUiCallRequest,
        cancellation: &PluginUiCancellation,
    ) -> Result<PluginUiCallResponse, PluginCallError> {
        self.runtime
            .repository_state
            .call_plugin_ui(request, cancellation)
    }

    /// 执行用户确认过的插件界面动作（`call_plugin_ui` 交回的 `actions`）。
    pub fn apply_plugin_ui_actions(
        &self,
        repo_id: String,
        plugin_id: String,
        actions: Vec<PluginUiAction>,
    ) -> Result<PluginUiActionsResult, String> {
        self.runtime
            .write(move |state| state.apply_plugin_ui_actions(&repo_id, &plugin_id, actions))
    }

    /// 撤销 `apply_plugin_ui_actions` 做成的那些。
    pub fn undo_plugin_ui_actions(
        &self,
        repo_id: String,
        done: Vec<PluginUiDone>,
    ) -> Result<PluginUiActionsResult, String> {
        self.runtime
            .write(move |state| state.undo_plugin_ui_actions(&repo_id, done))
    }

    pub fn get_plugin_data_directory(
        &self,
        plugin_id: String,
    ) -> Result<PluginDataDirectoryResponse, String> {
        self.runtime
            .write(move |state| state.get_plugin_data_directory(plugin_id))
    }

    pub fn get_plugin_config(&self, plugin_id: String) -> Result<PluginConfigSnapshot, String> {
        self.runtime
            .write(move |state| state.get_plugin_config(plugin_id))
    }

    pub fn set_plugin_config_value(
        &self,
        request: PluginConfigSetRequest,
    ) -> Result<PluginConfigSnapshot, String> {
        let snapshot = self
            .runtime
            .write(move |state| state.set_plugin_config_value(request))?;
        self.runtime.reload_mutsuki_plugins()?;
        Ok(snapshot)
    }

    pub fn delete_plugin_config_value(
        &self,
        request: PluginConfigDeleteRequest,
    ) -> Result<PluginConfigSnapshot, String> {
        let snapshot = self
            .runtime
            .write(move |state| state.delete_plugin_config_value(request))?;
        self.runtime.reload_mutsuki_plugins()?;
        Ok(snapshot)
    }

    /// 一次改几个设置，全部合格才写，插件只重载一次。
    pub fn update_plugin_config(
        &self,
        request: PluginConfigUpdateRequest,
    ) -> Result<PluginConfigSnapshot, String> {
        let snapshot = self
            .runtime
            .write(move |state| state.update_plugin_config(request))?;
        self.runtime.reload_mutsuki_plugins()?;
        Ok(snapshot)
    }

    pub fn list_plugins(&self) -> Result<Vec<PluginManifest>, String> {
        self.runtime.read(|state| state.list_plugins())
    }

    /// 启用插件自带的界面文件，读的时候已经校验过。
    pub fn load_plugin_uis(&self) -> Result<Vec<PluginUiBundle>, String> {
        self.runtime.read(|state| state.load_plugin_uis())
    }

    pub fn list_playlist_players(&self) -> Result<Vec<PlaylistPlayerContribution>, String> {
        self.runtime.read(|state| state.list_playlist_players())
    }

    pub fn list_plugin_hook_executions(
        &self,
        request: Option<PluginHookExecutionListRequest>,
    ) -> Result<PluginHookExecutionListResponse, String> {
        self.runtime
            .read(move |state| state.list_plugin_hook_executions(request.unwrap_or_default()))
    }

    pub fn set_plugin_enabled(
        &self,
        request: PluginEnabledRequest,
    ) -> Result<PluginMutationResponse, String> {
        let response = self
            .runtime
            .write(move |state| state.set_plugin_enabled(request))?;
        self.runtime.reload_mutsuki_plugins()?;
        Ok(response)
    }

    pub fn delete_plugin(&self, plugin_id: String) -> Result<PluginMutationResponse, String> {
        let response = self
            .runtime
            .write(move |state| state.delete_plugin(plugin_id))?;
        self.runtime.reload_mutsuki_plugins()?;
        Ok(response)
    }

    pub fn install_plugin_from_archive(
        &self,
        request: PluginInstallRequest,
    ) -> Result<PluginMutationResponse, String> {
        let response = self
            .runtime
            .write(move |state| state.install_plugin_from_archive(request))?;
        self.runtime.reload_mutsuki_plugins()?;
        Ok(response)
    }

    pub fn get_api_design_snapshot(&self) -> Result<ApiDesignSnapshot, String> {
        self.runtime.read(|state| state.get_api_design_snapshot())
    }
}
