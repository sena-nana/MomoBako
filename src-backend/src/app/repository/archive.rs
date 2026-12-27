//! 压缩包里面的浏览、缩略图和取文件。
//!
//! 打开包、解压都可能要几分钟，所以只在查包的位置时占资源库的锁，别的都在锁外面做。

use std::path::PathBuf;

use super::{FileBrowserService, RepositoryQueryService};
use crate::services::repository::{
    archive_file, archive_thumbnail, browse_archive, is_archive_path, outer_archive,
    unlock_archive, ArchiveBrowseRequest, ArchiveBrowseResponse, ArchiveLockState,
    ArchiveUnlockRequest, FilePreviewSourceResponse, FileReadRequest, ThumbnailRequest,
    ThumbnailResponse,
};
use crate::services::runtime::RepositoryRuntime;

/// 最外面那个包的绝对路径。
fn outer_file(runtime: &RepositoryRuntime, repo_id: &str, path: &str) -> Result<PathBuf, String> {
    let request = FileReadRequest {
        repo_id: repo_id.to_string(),
        path: outer_archive(path).to_string(),
    };
    runtime.read(move |state| state.resolve_file_path(request))
}

impl FileBrowserService {
    /// 列出压缩包里的一个文件夹，或者在包里找。要密码时结果里说明是哪个包。
    pub fn browse_archive(
        &self,
        request: ArchiveBrowseRequest,
    ) -> Result<ArchiveBrowseResponse, String> {
        let outer = outer_file(&self.runtime, &request.repo_id, &request.path)?;
        browse_archive(&self.runtime.repository_state, &outer, request)
    }

    /// 用密码打开一个包。打开了为空；密码只在它打开着的时候留在内存里。
    pub fn unlock_archive(
        &self,
        request: ArchiveUnlockRequest,
    ) -> Result<Option<ArchiveLockState>, String> {
        let outer = outer_file(&self.runtime, &request.repo_id, &request.archive_path)?;
        unlock_archive(&outer, &request.archive_path, &request.password)
    }

    /// 离开压缩包了：关掉有密码的，密码和解开的内容不留着。正在取进资源库的照样取完。
    pub fn close_locked_archives(&self) -> Result<(), String> {
        crate::services::mutsuki_host::close_secret_archives()
    }

    pub(super) fn archive_thumbnail(
        &self,
        request: ThumbnailRequest,
    ) -> Result<ThumbnailResponse, String> {
        let outer = outer_file(&self.runtime, &request.repo_id, &request.path)?;
        archive_thumbnail(&self.runtime.service_root(), &outer, request)
    }
}

impl RepositoryQueryService {
    /// 本地文件的绝对路径，给边读边解的播放用。检查和 `read_file` 相同，不记访问。压缩包里的先取到临时目录，
    /// 文件夹连同下级一起取，
    /// 包关了以后这个路径就没了。
    pub fn resolve_file_path(&self, request: FileReadRequest) -> Result<PathBuf, String> {
        if !is_archive_path(&request.path) {
            return self
                .runtime
                .read(move |state| state.resolve_file_path(request));
        }
        let outer = outer_file(&self.runtime, &request.repo_id, &request.path)?;
        archive_file(&outer, &request.path, &|| Ok(())).map(|(file, _)| file)
    }

    /// 压缩包里文件的预览来源。访问记在最外面的包上。
    pub(super) fn prepare_archive_preview(
        &self,
        request: FileReadRequest,
    ) -> Result<FilePreviewSourceResponse, String> {
        let file = self.resolve_file_path(request.clone())?;
        self.runtime
            .write(move |state| state.prepare_archive_preview(request, &file))
    }
}
