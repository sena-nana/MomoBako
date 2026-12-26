//! 看软件、游戏和代码项目的插件调用：清单 `contributes.workReader`。
//!
//! 这几类是拿来用的，不是拿来看的，插件只说里面有什么、能从哪个文件启动。启动由用户点了才做，插件没有这个能力。
//! 归哪个插件看素材类型，不看扩展名：同样是 exe，可能是安装包，也可能代表一整个游戏文件夹。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use super::active_host;
use super::asset_reader::drawn;
use super::file_call::{call_for_file, FailedFor, FileFailure, FileFailures};
use super::image_decoder::PluginImage;
use super::work_folder::{path_text, remove_folder, WorkFolder};
use crate::services::repository::{plugin_data_dir, work_reader_of, NativePluginSpec};

/// 截图、文档、启动项和语言各最多列这么多。
const MAX_LISTED: usize = 100;
/// 失败分开记：打不开和画不出缩略图互不相干。
const OPENING: u32 = 0;
const THUMBNAIL: u32 = 1;

/// 一件软件、游戏或项目里有什么，哪一部分都可以没有。
///
/// 插件交回的路径是绝对路径，应用服务交出去的是资源库里的路径；只有 `save` 一直是绝对路径。
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct WorkInfo {
    pub pictures: Vec<String>,
    pub cover: Option<String>,
    pub readme: Option<WorkText>,
    pub documents: Vec<WorkDocument>,
    /// 能启动的文件，最有把握的在前。
    pub launch: Vec<WorkLaunch>,
    /// 存档放在哪。可能在素材的文件夹外面，只用来显示和打开那个文件夹。
    pub save: Option<WorkPlace>,
    /// 签名里写的名字，没有核对过证书。
    pub signer: Option<String>,
    pub requirement: Option<String>,
    pub languages: Vec<WorkLanguage>,
    pub commit: Option<WorkCommit>,
    pub skipped: Option<WorkSkipped>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct WorkText {
    pub path: String,
    /// `markdown` 或 `text`。
    pub format: String,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct WorkDocument {
    pub title: String,
    pub path: String,
    /// 是文件夹时里面有几个文件。
    pub count: Option<usize>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct WorkLaunch {
    pub path: String,
    pub label: String,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct WorkPlace {
    pub path: String,
    pub label: String,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct WorkLanguage {
    pub name: String,
    pub percent: f32,
    /// `#RRGGBB`。
    pub color: String,
}

/// 最近一次提交。
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct WorkCommit {
    pub message: String,
    pub branch: String,
    pub at: String,
}

/// 大小里没算的生成目录。
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct WorkSkipped {
    pub names: Vec<String>,
    pub bytes: u64,
    pub files: usize,
    /// 上面这些里收进了库的有多少，`node_modules` 这样的不收。插件没说时当作全收了。
    pub listed_bytes: Option<u64>,
    pub listed_files: Option<usize>,
}

#[derive(Clone)]
struct Reader {
    plugin_id: String,
    open_action: String,
    thumbnail_action: String,
    /// 临时文件放在哪。
    folder: PathBuf,
}

/// 一代插件里能看软件、游戏和项目的插件，按素材类型排。
#[derive(Default)]
pub(super) struct WorkReaderTable {
    readers: BTreeMap<String, Reader>,
    failed: FileFailures,
}

impl WorkReaderTable {
    /// 按清单排出素材类型归谁。随附插件优先，其余按插件 ID。
    pub(super) fn new(service_root: &Path, specs: &[NativePluginSpec]) -> Self {
        let mut manifests = specs.iter().map(|spec| &spec.manifest).collect::<Vec<_>>();
        manifests.sort_by_key(|manifest| (manifest.source != "builtin", &manifest.plugin_id));
        let mut table = Self::default();
        for manifest in manifests {
            let declared = match work_reader_of(manifest) {
                None => continue,
                Some(Ok(declared)) => declared,
                Some(Err(reason)) => {
                    crate::app_log!(
                        "warn",
                        "plugin",
                        "workReaderIgnored",
                        "看软件、游戏和项目的插件声明不合规则，没有用它。",
                        serde_json::json!({ "pluginId": manifest.plugin_id, "reason": reason })
                    );
                    continue;
                }
            };
            let reader = Reader {
                plugin_id: manifest.plugin_id.clone(),
                open_action: declared.open_action,
                thumbnail_action: declared.thumbnail_action,
                folder: plugin_data_dir(service_root, &manifest.plugin_id).join("works"),
            };
            for kind in declared.kinds {
                table.readers.entry(kind).or_insert_with(|| reader.clone());
            }
        }
        table
    }

    fn reader(&self, kind: &str) -> Result<&Reader, String> {
        self.readers
            .get(kind)
            .ok_or_else(|| "没有能看这类素材的插件".to_string())
    }

    fn open(&self, kind: &str, path: &Path, folder: Option<&Path>) -> Result<WorkInfo, String> {
        let reader = self.reader(kind)?;
        self.failed.remembering(path, OPENING, || {
            let payload = payload(path, folder)?;
            let reply = call_for_file(&reader.plugin_id, &reader.open_action, payload, OPENING)?;
            serde_json::from_value::<WorkInfo>(reply)
                .map(checked)
                .map_err(|error| {
                    let reason = format!("插件的结果看不懂：{error}");
                    FileFailure::File(reason, FailedFor::Size(OPENING))
                })
        })
    }

    /// 画缩略图；插件说没什么可画的时候为空。
    fn thumbnail(
        &self,
        kind: &str,
        path: &Path,
        folder: Option<&Path>,
        edge: u32,
    ) -> Result<Option<PluginImage>, String> {
        let reader = self.reader(kind)?;
        self.failed.remembering(path, THUMBNAIL, || {
            let work = WorkFolder::create(&reader.folder).map_err(FileFailure::Host)?;
            let output = work.file("file");
            let mut payload = payload(path, folder)?;
            payload["maxEdge"] = edge.into();
            payload["outputPath"] = path_text(&output)?.into();
            let action = &reader.thumbnail_action;
            let reply = call_for_file(&reader.plugin_id, action, payload, THUMBNAIL)?;
            if reply.get("none") == Some(&serde_json::Value::Bool(true)) {
                return Ok(None);
            }
            drawn(&output, edge)
                .map(Some)
                .map_err(|reason| FileFailure::File(reason, FailedFor::Size(THUMBNAIL)))
        })
    }

    pub(super) fn clear_leftovers(&self) {
        for reader in self.readers.values() {
            remove_folder(&reader.folder);
        }
    }
}

fn payload(path: &Path, folder: Option<&Path>) -> Result<serde_json::Value, FileFailure> {
    let mut payload = serde_json::json!({ "absolutePath": path_text(path)? });
    if let Some(folder) = folder {
        payload["folder"] = path_text(folder)?.into();
    }
    Ok(payload)
}

/// 数量收在上限里，去掉写坏的比例。
fn checked(mut info: WorkInfo) -> WorkInfo {
    info.pictures.truncate(MAX_LISTED);
    info.documents.truncate(MAX_LISTED);
    info.launch.truncate(MAX_LISTED);
    info.languages.truncate(MAX_LISTED);
    info.languages
        .retain(|language| language.percent.is_finite() && language.percent > 0.0);
    info
}

/// 有没有插件能看这一类素材。
pub(crate) fn plugin_opens_work(kind: &str) -> bool {
    active_host().is_ok_and(|host| host.readers().works().reader(kind).is_ok())
}

/// `folder` 是素材代表的整个文件夹；单个文件没有。
pub(crate) fn open_work(
    kind: &str,
    path: &Path,
    folder: Option<&Path>,
) -> Result<WorkInfo, String> {
    active_host()?.readers().works().open(kind, path, folder)
}

pub(crate) fn work_thumbnail(
    kind: &str,
    path: &Path,
    folder: Option<&Path>,
    edge: u32,
) -> Result<Option<PluginImage>, String> {
    let works = active_host()?.readers().works();
    works.thumbnail(kind, path, folder, edge)
}

/// 用户要求重试：忘掉以前的失败。
pub(crate) fn retry_work(path: &Path) {
    if let Ok(host) = active_host() {
        host.readers().works().failed.forget(path);
    }
}
