//! 全库查重：列出一样的和看着像的，记下「都留着」，看着像的合成一组。并成一份走任务协议 `DuplicatesMerge`。

use crate::services::repository::{
    CombineRequest, KeepAllRequest, MetadataBatchResponse, SameFiles, SimilarPictures,
    SimilarRequest,
};
use crate::services::runtime::RepositoryRuntime;

#[derive(Clone)]
pub struct RepositoryDuplicates {
    runtime: RepositoryRuntime,
}

impl RepositoryDuplicates {
    pub fn new(runtime: RepositoryRuntime) -> Self {
        Self { runtime }
    }

    /// 内容一样的有哪几组。
    pub fn list_same(&self, repo_id: String) -> Result<SameFiles, String> {
        self.runtime.read(|state| state.list_same(&repo_id))
    }

    /// 换到别的资源库了：停掉后台给这个库读的引用，清掉记着的。再列时重新读。
    pub fn forget_reading(&self, repo_id: &str) -> Result<(), String> {
        self.runtime.read(|state| {
            state.forget_references(repo_id);
            Ok(())
        })
    }

    /// 看着像的有哪几组。没看过的图在后台接着看，再问一次就多几张。
    pub fn list_similar(&self, request: SimilarRequest) -> Result<SimilarPictures, String> {
        self.runtime.read(|state| state.list_similar(request))
    }

    /// 这几件都留着，以后不再列在一起。交回登记的编号，能撤；早就定过的没有。
    pub fn keep_all(&self, request: KeepAllRequest) -> Result<Option<String>, String> {
        self.runtime
            .write(|state| state.keep_all_duplicates(request))
    }

    /// 看着像的合成一组，只动用户看到的那几张。
    pub fn combine_similar(
        &self,
        request: CombineRequest,
    ) -> Result<MetadataBatchResponse, String> {
        self.runtime.write(|state| state.combine_similar(request))
    }
}
