//! 清单 `contributes.nearbyFiles`：哪些格式用到旁边别的文件，写着的引用怎么读。
//!
//! 只有声明，不用起插件进程。写错了整份清单不收，不然插件作者以为声明了，查重时却照样把贴图当多余的移走。

use super::*;

/// 一个插件声明的。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in super::super) struct NearbyFiles {
    /// 只知道会用到旁边的，宿主读不出是哪几个。
    pub(in super::super) extensions: Vec<String>,
    /// 宿主照着写法读得出的。
    pub(in super::super) references: Vec<ReferenceRule>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in super::super) struct ReferenceRule {
    pub(in super::super) extensions: Vec<String>,
    pub(in super::super) syntax: ReferenceSyntax,
}

/// 引用写在哪。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(in super::super) enum ReferenceSyntax {
    /// JSON 里的这几处，`*` 是每一个。
    JsonPointers(Vec<String>),
    /// 文字里以这几个词开头的行，不分大小写。
    LineWords(Vec<String>),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Declared {
    #[serde(default)]
    extensions: Vec<String>,
    #[serde(default)]
    references: Vec<DeclaredRule>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeclaredRule {
    extensions: Vec<String>,
    #[serde(default)]
    json_pointers: Vec<String>,
    #[serde(default)]
    line_words: Vec<String>,
}

/// 读出声明，没写的是空的。读清单时用它把写错的挡在外面。
pub(in super::super) fn nearby_files_of(manifest: &PluginManifest) -> Result<NearbyFiles, String> {
    let Some(declared) = manifest.contributes.get("nearbyFiles") else {
        return Ok(NearbyFiles::default());
    };
    checked(declared).map_err(|reason| {
        crate::app_log!(
            "warn",
            "plugin.runtime",
            "invalidPluginManifest",
            "插件清单的 nearbyFiles 写错了，不加载。",
            serde_json::json!({
                "pluginId": manifest.plugin_id, "nearbyFiles": declared, "error": reason
            })
        );
        format!(
            "invalid plugin manifest: {}: contributes.nearbyFiles: {reason}",
            manifest.plugin_id
        )
    })
}

fn checked(declared: &serde_json::Value) -> Result<NearbyFiles, String> {
    let read = Declared::deserialize(declared).map_err(|error| error.to_string())?;
    if read.extensions.is_empty() && read.references.is_empty() {
        return Err("needs extensions or references".to_string());
    }
    let references = read.references.into_iter().map(|rule| {
        let pointer = |pointer: &String| pointer.len() > 1 && pointer.starts_with('/');
        let word = |word: &String| !word.is_empty() && !word.contains(char::is_whitespace);
        let syntax = match (rule.json_pointers, rule.line_words) {
            (pointers, words) if words.is_empty() && !pointers.is_empty() => {
                if !pointers.iter().all(pointer) {
                    return Err("jsonPointers must look like /images/*/uri".to_string());
                }
                ReferenceSyntax::JsonPointers(pointers)
            }
            (pointers, words) if pointers.is_empty() && !words.is_empty() => {
                if !words.iter().all(word) {
                    return Err("lineWords must be single words".to_string());
                }
                ReferenceSyntax::LineWords(words)
            }
            _ => return Err("a reference needs either jsonPointers or lineWords".to_string()),
        };
        if rule.extensions.is_empty() {
            return Err("a reference needs extensions".to_string());
        }
        Ok(ReferenceRule {
            extensions: plain(rule.extensions)?,
            syntax,
        })
    });
    Ok(NearbyFiles {
        references: references.collect::<Result<_, String>>()?,
        extensions: plain(read.extensions)?,
    })
}

/// 去掉点，都写成小写。
fn plain(extensions: Vec<String>) -> Result<Vec<String>, String> {
    let extensions = extensions.into_iter().map(|written| {
        let extension = written.trim().trim_start_matches('.').to_ascii_lowercase();
        match extension.is_empty() {
            true => Err(format!("not an extension: {written:?}")),
            false => Ok(extension),
        }
    });
    extensions.collect()
}
