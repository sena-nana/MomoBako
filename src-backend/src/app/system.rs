//! 宿主调用的系统辅助接口：写入用户选定路径的文件、系统日志和外部 API 连接状态。

use crate::services::logging::{clear_logs, list_logs, write_log};
use crate::services::repository::{
    SystemLogPage, SystemLogQuery, SystemLogRecord, SystemLogWriteRequest,
};
use crate::services::runtime::{
    ExternalApiConnectionStatus, ExternalClientsSnapshot, RepositoryRuntime,
};

#[derive(Clone)]
pub struct SystemService {
    runtime: RepositoryRuntime,
}

impl SystemService {
    pub fn new(runtime: RepositoryRuntime) -> Self {
        Self { runtime }
    }

    /// 外部接口的地址和是否就绪，不暴露 Runtime 内部细节。
    pub fn get_external_api_connection_status(
        &self,
    ) -> Result<ExternalApiConnectionStatus, String> {
        Ok(self.runtime.external_api.status())
    }

    /// 配过对的外部程序，和正开着的配对码。
    pub fn external_clients(&self) -> Result<ExternalClientsSnapshot, String> {
        self.runtime.external_api.clients()
    }

    /// 出一串新的配对码，之前没用掉的作废。
    pub fn begin_external_pairing(&self) -> Result<ExternalClientsSnapshot, String> {
        self.runtime.external_api.begin_pairing()
    }

    /// 断开一个外部程序，它的钥匙立刻不认。
    pub fn disconnect_external_client(
        &self,
        client_id: &str,
    ) -> Result<ExternalClientsSnapshot, String> {
        self.runtime.external_api.disconnect(client_id)
    }

    /// 给内置调试页对外部接口的一次请求签名，返回要加的请求头。
    pub fn sign_external_request(
        &self,
        method: &str,
        url: &str,
        body: &[u8],
    ) -> Result<Vec<(String, String)>, String> {
        self.runtime.external_api.sign(method, url, body)
    }

    /// 返回系统日志分页结果，供日志中心面板读取。
    pub fn list_system_logs(&self, query: Option<SystemLogQuery>) -> Result<SystemLogPage, String> {
        list_logs(query)
    }

    /// 写入一条来自宿主界面的系统日志。
    pub fn write_system_log(
        &self,
        request: SystemLogWriteRequest,
    ) -> Result<SystemLogRecord, String> {
        write_log(request)
    }

    /// 清空系统日志文件与内存缓存。
    pub fn clear_system_logs(&self) -> Result<(), String> {
        clear_logs()
    }
}
