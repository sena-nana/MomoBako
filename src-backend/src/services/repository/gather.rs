//! 收集口：所有进库的东西都走这一条流水线。
//!
//! 入口（打开对话框、拖入、粘贴、截屏、扩展和外部程序、监视文件夹、压缩包、Eagle、库内复制）只说清楚要收什么，
//! 写成 [`Job`]；怎么写文件、怎么查重、怎么起名、怎么记来历都在这里，别处不再各写一份。
//!
//! - `take`：各种来源取到暂存；网址由 `net` 下载，能连哪里由 `address` 说，压缩包借用浏览压缩包时的读取插件；
//! - `cover`：不进库、只要内容的一张图，借 `net` 取；
//! - `staging`：暂存文件夹、它的锁和进库计划；
//! - `duplicates`：库里有没有一样的；
//! - `naming`：重名加序号；
//! - `commit`：拿着写锁一次放进库里，断电以后照计划接着放完；
//! - `origin`：来历和标签怎么写、怎么并；
//! - `rules`：「收进这个文件夹就加这些标签」；
//! - `watch`：盯着库外的文件夹；
//! - `page`：从拖进来的网页片段和文字里认出地址。
//!
//! 取东西很慢，不占写锁；[`commit`] 很快，拿着写锁一口气做完。

use super::*;

mod address;
mod commit;
mod cover;
mod duplicates;
mod naming;
mod net;
mod origin;
mod page;
mod rules;
mod staging;
mod take;
#[cfg(test)]
mod tests;
mod watch;

pub(super) use self::address::AskedFrom;
pub(super) use self::commit::{Collector, Placed, Sentence};
pub(super) use self::cover::{download_bytes, CoverLimits};
pub(super) use self::naming::{sanitize_filename, sanitize_segment};
pub(super) use self::origin::{clean as clean_origin, common_site, PAGE_URL};
pub(crate) use self::page::{read_dropped_page, read_dropped_text};
pub(super) use self::rules::{folder_tag_rules, folder_tags, set_folder_tags, write_folder_tags};
pub(super) use self::staging::{clear_old_bytes, recover_unfinished, stage_bytes};
pub(crate) use self::watch::start_worker as start_watching;
pub(super) use self::watch::{
    delete_watch_rule, forget_library, libraries_changed, list_watch_rules, pause_overlapping,
    save_watch_rule, set_watch_rule_tags, tags_of_watch_rule, take_away, watch_rule_source,
    watch_rule_tags, watching, Libraries, Original, Watching,
};

use self::commit::{commit, Plan};
use self::duplicates::Superseded;
use self::staging::{Parcel, Staging};
use self::take::{Taken, Taker};

/// 拿着写锁做一件事。由长任务按自己的办法拿锁。
pub(crate) type Locked<'a> =
    &'a dyn Fn(&mut dyn FnMut() -> Result<(), String>) -> Result<(), String>;

/// 一件没收成的原因。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Failure {
    pub(super) code: &'static str,
    pub(super) reason: String,
    pub(super) retryable: bool,
}

impl Failure {
    pub(super) fn new(code: &'static str, reason: impl Into<String>) -> Self {
        Self {
            code,
            reason: reason.into(),
            retryable: false,
        }
    }

    /// 过一会儿再试也许就行。
    pub(super) fn passing(code: &'static str, reason: impl Into<String>) -> Self {
        Self {
            retryable: true,
            ..Self::new(code, reason)
        }
    }
}

impl From<String> for Failure {
    fn from(reason: String) -> Self {
        Self::new("importRejected", reason)
    }
}

/// 测试里在 `at` 这一刻把盯着的文件夹都看一遍，不等真的过那么久。
#[cfg(test)]
pub(crate) fn look_at_watched(state: &RepositoryState, at: std::time::Instant) {
    let look = self::watch::Look {
        everything: true,
        ..Default::default()
    };
    let passed = state.watching.pass(state, &|work| work(), at, &look);
    passed.expect("pass");
}

/// 要收的一件，宿主自己的说法。界面来的请求由 [`GatherItem`] 换成它。
#[derive(Debug, Clone)]
pub(super) struct Wanted {
    /// 请求里的第几件，报结果用。
    pub(super) index: usize,
    pub(super) source: Source,
    /// 放进资源库的哪个文件夹。
    pub(super) parent: String,
    pub(super) name: Option<String>,
    pub(super) metadata: BTreeMap<String, serde_json::Value>,
    /// `metadata` 里哪些说的是文件本身、是谁填的，文件内容变了要跟着换。别的都算用户的。
    pub(super) origins: Origins,
    pub(super) tags: Vec<String>,
    /// 同一份内容另外还要放在哪几处：文件夹和名字。只有 Eagle 的「一件在几个文件夹里」用。
    pub(super) companions: Vec<(String, String)>,
    /// 收进来就放进回收站，也不和库里的比。Eagle 里已经删掉的用。
    pub(super) trashed: bool,
    /// 收进来换掉库里的这一件：旧的进回收站，新的接着用它的位置和编号。盯着的文件又长大了时用。
    pub(super) instead_of: Option<Superseded>,
}

impl Wanted {
    pub(super) fn new(index: usize, source: Source, parent: &str) -> Self {
        Self {
            index,
            source,
            parent: parent.to_string(),
            name: None,
            metadata: BTreeMap::new(),
            origins: Origins::new(),
            tags: Vec::new(),
            companions: Vec::new(),
            trashed: false,
            instead_of: None,
        }
    }

    /// 还没取到时怎么叫它。
    fn label(&self) -> String {
        if let Some(name) = &self.name {
            return name.clone();
        }
        match &self.source {
            Source::Local { path, .. } => path.file_name().map_or_else(
                || path.to_string_lossy().to_string(),
                |name| name.to_string_lossy().to_string(),
            ),
            Source::Bytes { .. } => "剪贴板里的图片".to_string(),
            Source::Url { url, .. } => naming::name_from_url(url).unwrap_or_else(|| url.clone()),
            Source::Archive { path, .. } | Source::Library { path, .. } => {
                operation::entry_name(path).to_string()
            }
        }
    }
}

#[derive(Debug, Clone)]
pub(super) enum Source {
    /// `link` 为真时先试硬链接，不行再复制。
    Local {
        path: PathBuf,
        link: bool,
    },
    Bytes {
        token: String,
    },
    Url {
        url: String,
        headers: BTreeMap<String, String>,
        /// 在哪里要的，定能不能去内网取。
        from: AskedFrom,
        /// 地址指着一个网页时不收：用户拖的是链接，不是这个网页文件。
        refuse_pages: bool,
    },
    Archive {
        path: String,
        entries: Vec<String>,
    },
    Library {
        path: String,
        link: bool,
    },
}

/// 一次收集要做的全部。
pub(super) struct Job<'j> {
    pub(super) repo_id: String,
    pub(super) parent: String,
    pub(super) wanted: Vec<Wanted>,
    pub(super) on_duplicate: DuplicateChoice,
    pub(super) collector: Collector,
    pub(super) limits: net::DownloadLimits,
    /// 没有就建的文件夹，空的也留着。
    pub(super) folders: Vec<String>,
    /// 这一批里内容一样的几件都收，只和库里已有的比。
    pub(super) keep_twins: bool,
    /// 要放的那个文件夹没有时就建。
    pub(super) make_parent: bool,
    /// 从盯着的文件夹收的，放好以后记进收过的。
    pub(super) notes: Option<watch::Notes>,
    pub(super) after: After<'j>,
}

/// 文件都进了库、索引也更新了以后，还要在同一件事里做的。收到放好的和库里本来就有的。
pub(super) type After<'j> = Option<
    Box<dyn FnMut(&mut Operation<'_>, &[Placed], &[GatherDuplicate]) -> Result<(), String> + 'j>,
>;

impl Job<'_> {
    pub(super) fn new(
        repo_id: &str,
        parent: &str,
        wanted: Vec<Wanted>,
        collector: Collector,
    ) -> Self {
        Self {
            repo_id: repo_id.to_string(),
            parent: parent.to_string(),
            wanted,
            on_duplicate: DuplicateChoice::default(),
            collector,
            limits: net::DownloadLimits::default(),
            folders: Vec::new(),
            keep_twins: false,
            make_parent: false,
            notes: None,
            after: None,
        }
    }
}

/// 跑流水线要用到的几样，由调用方给。
pub(crate) struct Gather<'a> {
    pub(crate) state: &'a RepositoryState,
    pub(crate) cancellation: &'a dyn CancellationCheck,
    pub(crate) report: &'a dyn Fn(GatherProgress),
    pub(crate) locked: Locked<'a>,
}

impl Gather<'_> {
    /// 界面来的请求。
    pub(crate) fn run(&self, request: GatherRequest) -> Result<GatherResponse, String> {
        let parent = normalize_directory_path(request.parent_path.as_deref().unwrap_or_default())?;
        let sentence = sentence_for(request.method, &request.items);
        let note = origin::common_site(request.items.iter().map(|item| {
            let address = match &item.source {
                GatherSource::Url { url, .. } => Some(url.as_str()),
                _ => None,
            };
            (&item.metadata, address)
        }));
        let wanted = request
            .items
            .into_iter()
            .enumerate()
            .map(|(index, mut item)| {
                let source = match item.source {
                    GatherSource::Path { path } => Source::Local {
                        path: PathBuf::from(path),
                        link: true,
                    },
                    GatherSource::Staged { token } => Source::Bytes { token },
                    GatherSource::Url {
                        url,
                        mut headers,
                        from_page,
                    } => {
                        let page = item.metadata.get(origin::PAGE_URL);
                        let page = page.and_then(serde_json::Value::as_str).map(str::to_string);
                        // 不少网站不说在哪个网页上看到的就不给图。
                        let told = page.as_deref().and_then(|page| net::referrer(page, &url));
                        if let Some(told) = told {
                            headers.entry("Referer".to_string()).or_insert(told);
                        }
                        Source::Url {
                            url,
                            headers,
                            from: AskedFrom {
                                browser: from_page || request.method == GatherMethod::WebDrop,
                                page,
                                frame: None,
                            },
                            refuse_pages: true,
                        }
                    }
                    GatherSource::Archive { path, entries } => Source::Archive { path, entries },
                    GatherSource::Library { path } => Source::Library { path, link: true },
                };
                origin::clean(&mut item.metadata);
                Wanted {
                    name: item.name,
                    metadata: item.metadata,
                    tags: item.tags,
                    ..Wanted::new(index, source, &parent)
                }
            });
        let collector = Collector {
            origin: self.state.desktop_origin(),
            kind: OperationKind::Import,
            code: request.method.code().to_string(),
            sentence,
            note,
        };
        self.run_job(Job {
            on_duplicate: request.on_duplicate,
            make_parent: request.method == GatherMethod::Archive,
            ..Job::new(&request.repo_id, &parent, wanted.collect(), collector)
        })
    }

    /// 整条流水线：先不占写锁把每一件取到暂存，再拿着写锁一次放进库里。
    pub(super) fn run_job(&self, mut job: Job<'_>) -> Result<GatherResponse, String> {
        self.cancellation.checkpoint()?;
        let state = self.state;
        state.ensure_initialized()?;
        let repo = state.load_repository_record(&job.repo_id)?;
        ensure_repository_supports_local_write_access(&repo, "collecting files")?;
        if job.wanted.is_empty() && job.folders.is_empty() {
            return Err("没有要收的东西".to_string());
        }
        let root = PathBuf::from(&repo.summary.path);
        let parent = resolve_repository_relative_path(&root, &job.parent)?;
        if !parent.is_dir() && !(job.make_parent && !parent.exists()) {
            return Err(format!("directory not found: {}", job.parent));
        }

        let mut response = GatherResponse {
            repo_id: job.repo_id.clone(),
            parent_path: job.parent.clone(),
            ..GatherResponse::default()
        };
        let staging = Staging::create(&root)?;
        let staged = job.wanted.iter().filter_map(|wanted| match &wanted.source {
            Source::Bytes { token } => Some((wanted.index, token.clone())),
            _ => None,
        });
        let staged = staged.collect::<Vec<_>>();
        let taken = self.take_all(&repo, &staging, &mut job, &mut response)?;
        if taken.is_empty() && job.folders.is_empty() {
            return Ok(response);
        }
        let mut plan = Plan::new(&job, taken);
        let total = plan.len() as u64;
        (self.report)(GatherProgress {
            phase: "commit".to_string(),
            label: "正在放进资源库".to_string(),
            current: total,
            total,
            percent: None,
        });
        (self.locked)(&mut || {
            // 从这里往后一口气做完，不再看取消。
            self.cancellation.checkpoint()?;
            commit(state, &staging, &mut plan, &mut job.after, &mut response)
        })?;
        plan.note(state, &response)?;
        staging.done();
        // 存着的图收好了就删；没收成的留着，还能再试一次。
        for (index, token) in staged {
            if !response.failed.iter().any(|failure| failure.index == index) {
                staging::forget_bytes(&state.root, &token);
            }
        }
        Ok(response)
    }

    /// 逐件取。一件失败记下来接着取下一件；取消时整批作废，已经取到的随暂存一起删掉。
    fn take_all(
        &self,
        repo: &RepositoryRecord,
        staging: &Staging,
        job: &mut Job<'_>,
        response: &mut GatherResponse,
    ) -> Result<Vec<Taken>, String> {
        let total = job.wanted.len() as u64;
        let mut taker = Taker::new(self.state, repo, staging, self.cancellation, job.limits);
        taker.on_duplicate = job.on_duplicate;
        let mut taken = Vec::with_capacity(job.wanted.len());
        for (current, wanted) in job.wanted.drain(..).enumerate() {
            self.cancellation.checkpoint()?;
            let (index, label) = (wanted.index, wanted.label());
            let report = |part: Option<f64>| {
                let done = current as f64 + part.unwrap_or_default().clamp(0.0, 1.0);
                (self.report)(GatherProgress {
                    phase: "take".to_string(),
                    label: format!("正在取 {label}"),
                    current: current as u64,
                    total,
                    percent: (total > 0).then(|| done * 100.0 / total as f64),
                });
            };
            report(None);
            let mut failures = Vec::new();
            match taker.take(wanted, &report, &mut failures) {
                Ok(mut found) => taken.append(&mut found),
                Err(failure) => failures.push((label.clone(), failure)),
            }
            // 取消时手上这件多半是报错停下的，不算它自己的错。
            self.cancellation.checkpoint()?;
            for (name, failure) in failures {
                response.failed.push(failed(index, name, failure));
            }
        }
        Ok(taken)
    }
}

/// 记日志，并写成交给调用方的样子。
fn failed(index: usize, name: String, failure: Failure) -> GatherFailure {
    log(
        "warn",
        "itemFailed",
        "有一件没收进来。",
        serde_json::json!({ "index": index, "code": failure.code, "reason": failure.reason }),
    );
    GatherFailure {
        index,
        name,
        code: failure.code.to_string(),
        reason: failure.reason,
        retryable: failure.retryable,
    }
}

/// 「最近做过的事」里怎么说。
fn sentence_for(method: GatherMethod, items: &[GatherItem]) -> Sentence {
    let before = match method {
        GatherMethod::Picker => "收进来",
        GatherMethod::Drop => "拖进来",
        GatherMethod::WebDrop => "从网页拖进来",
        GatherMethod::Paste => "从剪贴板收进来",
        GatherMethod::Screenshot => "截屏收进来",
        GatherMethod::Download => "下载进来",
        GatherMethod::Archive => {
            let archive = items.iter().find_map(|item| match &item.source {
                GatherSource::Archive { path, .. } => Some(path.replace('\\', "/")),
                _ => None,
            });
            let archive = archive.unwrap_or_default();
            return Sentence::counted(format!("从「{}」里取出来", operation::entry_name(&archive)));
        }
    };
    Sentence::counted(before)
}

/// 收集口的日志。
fn log(level: &str, action: &str, message: &str, detail: serde_json::Value) {
    crate::app_log!(level, "repository.gather", action, message, detail);
}
