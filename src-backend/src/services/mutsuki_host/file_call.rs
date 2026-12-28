//! 把一个文件交给进程插件：插件刚重启时等一会儿再发，没成的文件记住原因。图片解码和取页共用。
//!
//! 没成的文件内容没变以前不再送：不然每次翻到那里都要再等一遍，会让插件退出的文件还会用完它的重启次数，别的
//! 文件也打不开。用户刷新缩略图或点重试时忘掉重来，重载插件也会。

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

use super::call_plugin;
use crate::services::plugin_error::{ends_process, is_host_error, was_not_sent};

/// 插件刚重启过或排队时被打断的，调用没有发出去；从第一次被退回算起最多等这么久，比最长的退避（8 秒）长。
const RETRY_FOR: Duration = Duration::from_secs(10);
const RETRY_EVERY: Duration = Duration::from_millis(200);
/// 插件自己报的失败记这么久：也可能是磁盘满、文件被占用这类一时的原因。
const FAILURE_KEPT: Duration = Duration::from_secs(600);
/// 认一份文件用的：路径、大小、修改时间。
pub(super) type FileMark = (PathBuf, u64, Option<SystemTime>);

/// 记住的一次失败是对哪个尺寸说的。插件自己报的只对那个尺寸，解大图来不及的，小图可能还行，过了
/// [`FAILURE_KEPT`] 也会再试；让进程退出或被宿主按超时结束的，哪个尺寸都不再试。
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum FailedFor {
    Size(u32),
    Any,
}

/// 一次调用为什么没成：是这个文件的问题，还是宿主或插件一时用不了。只有前一种记住。
pub(super) enum FileFailure {
    File(String, FailedFor),
    Host(String),
}

impl FileFailure {
    pub(super) fn into_reason(self) -> String {
        match self {
            Self::File(reason, _) | Self::Host(reason) => reason,
        }
    }
}

/// 解不开的文件和原因。
#[derive(Default)]
pub(super) struct FileFailures(Mutex<HashMap<(FileMark, FailedFor), (String, Instant)>>);

impl FileFailures {
    /// 做一件要插件打开这个文件的事；同一份文件上次没成的不再做，直接说上次的原因。
    pub(super) fn remembering<T>(
        &self,
        path: &Path,
        size: u32,
        attempt: impl FnOnce() -> Result<T, FileFailure>,
    ) -> Result<T, String> {
        let mark = file_mark(path)?;
        if let Some(reason) = self.find(&mark, size) {
            return Err(format!("{reason}（文件没变，没有再试；刷新缩略图会重试）"));
        }
        let result = attempt();
        if let Err(FileFailure::File(reason, scope)) = &result {
            if let Ok(mut failed) = self.0.lock() {
                failed.insert((mark, *scope), (reason.clone(), Instant::now()));
            }
        }
        result.map_err(FileFailure::into_reason)
    }

    fn find(&self, mark: &FileMark, size: u32) -> Option<String> {
        let failed = self.0.lock().ok()?;
        [FailedFor::Any, FailedFor::Size(size)]
            .into_iter()
            .find_map(|scope| {
                let (reason, at) = failed.get(&(mark.clone(), scope))?;
                let kept = scope == FailedFor::Any || at.elapsed() < FAILURE_KEPT;
                kept.then(|| reason.clone())
            })
    }

    /// 忘掉这个文件的失败，下一次重新试。
    pub(super) fn forget(&self, path: &Path) {
        if let Ok(mut failed) = self.0.lock() {
            failed.retain(|((failed_path, ..), _), _| failed_path != path);
        }
    }
}

/// 发出调用。前一个文件刚让插件重启时，这次调用会在发出以前被退回，等一会儿再发。
pub(super) fn call_for_file(
    plugin_id: &str,
    action: &str,
    payload: serde_json::Value,
    size: u32,
) -> Result<serde_json::Value, FileFailure> {
    let mut returned_at = None;
    let reason = loop {
        match call_plugin(plugin_id, action, payload.clone()) {
            // 排队可能很久，从第一次被退回开始算。
            Err(error)
                if was_not_sent(&error)
                    && returned_at.get_or_insert_with(Instant::now).elapsed() < RETRY_FOR =>
            {
                std::thread::sleep(RETRY_EVERY);
            }
            Ok(reply) => return Ok(reply),
            Err(error) => break error,
        }
    };
    Err(if ends_process(&reason) {
        FileFailure::File(reason, FailedFor::Any)
    } else if is_host_error(&reason) {
        FileFailure::Host(reason)
    } else {
        FileFailure::File(reason, FailedFor::Size(size))
    })
}

pub(super) fn file_mark(path: &Path) -> Result<FileMark, String> {
    let info = fs::metadata(path).map_err(|error| format!("文件读不出来：{error}"))?;
    Ok((path.to_path_buf(), info.len(), info.modified().ok()))
}
