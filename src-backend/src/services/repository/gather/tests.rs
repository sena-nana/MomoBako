//! 收集口的测试：结果、查重、重名、取消、断电、磁盘满、来源中途变化、两个进程、网址。

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicUsize, Ordering};

use super::watch::{settle_left, take_away, Look, Original, Whose};
use super::*;
use crate::services::repository::internal_tests::{
    metadata_for_asset_path,
    operation::{undo_operation, Bench},
};
use serde_json::json;
use std::net::TcpListener;
use std::time::Instant;

mod download;
mod entrances;
mod pipeline;
mod safety;
mod take_away;
mod watch;
mod watch_replaced;
mod watch_trouble;

/// 一个资源库，旁边有一个放来源的文件夹。
pub(super) struct Yard {
    pub(super) bench: Bench,
    pub(super) outside: PathBuf,
}

impl Yard {
    pub(super) fn new(name: &str) -> Self {
        let bench = Bench::new(name);
        let outside = bench.root.join("外面");
        fs::create_dir_all(&outside).expect("outside");
        Self { bench, outside }
    }

    /// 在库外写一个文件，交回它的来源。
    pub(super) fn file(&self, name: &str, content: &str) -> GatherSource {
        let path = self.outside.join(name);
        fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        fs::write(&path, content).expect("file");
        self.outside_path(name)
    }

    pub(super) fn outside_path(&self, name: &str) -> GatherSource {
        let path = self.outside.join(name).to_string_lossy().to_string();
        GatherSource::Path { path }
    }

    pub(super) fn request(&self, sources: Vec<GatherSource>) -> GatherRequest {
        GatherRequest {
            repo_id: self.bench.repo_id.clone(),
            parent_path: Some("图".to_string()),
            method: GatherMethod::Drop,
            on_duplicate: DuplicateChoice::Merge,
            items: sources.into_iter().map(item).collect(),
        }
    }

    pub(super) fn run(&self, request: GatherRequest) -> GatherResponse {
        self.try_run(request, &NeverCancelled).expect("gather")
    }

    pub(super) fn gather(&self, sources: Vec<GatherSource>) -> GatherResponse {
        self.run(self.request(sources))
    }

    pub(super) fn try_run(
        &self,
        request: GatherRequest,
        cancellation: &dyn CancellationCheck,
    ) -> Result<GatherResponse, String> {
        Gather {
            cancellation,
            ..test_support::gather_on(&self.bench.state)
        }
        .run(request)
    }

    pub(super) fn metadata(&self, path: &str) -> BTreeMap<String, serde_json::Value> {
        metadata_for_asset_path(&self.bench.state, &self.bench.repo_id, path)
    }

    pub(super) fn staging_is_empty(&self) -> bool {
        let folder = self.bench.folder.join(".momo/gather");
        !folder.exists() || fs::read_dir(folder).expect("staging").next().is_none()
    }

    pub(super) fn recover(&self) {
        let (state, repo_id) = (&self.bench.state, &self.bench.repo_id);
        state
            .recover_operations(repo_id, &Alone)
            .expect("operations");
        state.recover_gathering(repo_id).expect("gathering");
    }
}

pub(super) fn item(source: GatherSource) -> GatherItem {
    GatherItem {
        source,
        name: None,
        metadata: BTreeMap::new(),
        tags: Vec::new(),
    }
}

pub(super) fn paths(response: &GatherResponse) -> Vec<&str> {
    let collected = response.collected.iter();
    collected.map(|entry| entry.path.as_str()).collect()
}

/// 问到第几次就说停。
pub(super) struct StopAfter(pub(super) AtomicUsize);
impl CancellationCheck for StopAfter {
    fn is_cancelled(&self) -> bool {
        let left = self
            .0
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |left| {
                left.checked_sub(1)
            });
        left.is_err()
    }
}
