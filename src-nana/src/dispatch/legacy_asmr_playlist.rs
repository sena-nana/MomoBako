//! 旧版的「ASMR 播放列表」并进播放集。
//!
//! 旧列表存在设置目录的 `asmr-playlist.json`，各资源库的条目混在一个数组里。侧栏读一个资源库的播放集时，
//! 先把属于它的条目加进一个播放集，成功以后才从文件里去掉这几条；别的资源库等轮到它们时再转。
//! 首次改写前另存一份 `asmr-playlist.json.bak`。哪一步失败都记日志，文件原样留着，下次再转。

use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use serde_json::Value;

use crate::backend::app::repository::RepositoryInteractionService;
use crate::backend::services::repository::{
    PlaylistItemsByPathsAddRequest, PlaylistMutationRequest,
};

const PLAYLIST_NAME: &str = "ASMR 播放列表";
const PLAYER_TYPE: &str = "momobako.playlist.audio-sequence";

/// 几个窗口或连着两次刷新会同时来转，读、加、改写要一次做完。
static MIGRATING: Mutex<()> = Mutex::new(());

/// 列播放集之前调用：把旧列表里属于这个资源库的条目转成播放集。没有旧文件时什么都不做。
pub(super) fn migrate(interaction: &RepositoryInteractionService, repo_id: &str) {
    let path = crate::settings::default_path().with_file_name("asmr-playlist.json");
    let moved = move_entries(&path, repo_id, |paths| add(interaction, repo_id, paths));
    match moved {
        Ok(0) => {}
        Ok(count) => eprintln!("Nana 旧的 ASMR 播放列表已转成播放集：{repo_id}，处理了 {count} 条"),
        Err(error) => eprintln!("Nana 旧的 ASMR 播放列表没有转成播放集：{repo_id}：{error}"),
    }
}

/// 播放集的编号固定，上次加到一半再来一次还是加进同一个；重复的条目由后端去掉，已经不在的文件跳过。
fn add(
    interaction: &RepositoryInteractionService,
    repo_id: &str,
    paths: Vec<String>,
) -> Result<(), String> {
    let playlist_id = format!("asmr-playlist-{repo_id}");
    let existing = interaction.list_playlists(repo_id.to_string())?;
    if !existing
        .iter()
        .any(|playlist| playlist.playlist_id == playlist_id)
    {
        interaction.create_playlist(PlaylistMutationRequest {
            repo_id: repo_id.to_string(),
            playlist_id: Some(playlist_id.clone()),
            name: PLAYLIST_NAME.into(),
            player_type_id: PLAYER_TYPE.into(),
        })?;
    }
    let detail = interaction.add_playlist_items_by_paths(PlaylistItemsByPathsAddRequest {
        repo_id: repo_id.to_string(),
        playlist_id,
        paths: paths.clone(),
        expected: Vec::new(),
    })?;
    for path in &paths {
        if !detail.items.iter().any(|item| item.path == *path) {
            eprintln!(
                "Nana 旧的 ASMR 播放列表有一条没转：{repo_id} 里没有 {path}，或者播放集放不了它；备份里还有"
            );
        }
    }
    Ok(())
}

/// 取出这个资源库的条目交给 `add`，成功后把其余的写回；一条不剩时删掉文件。返回转了几条。
fn move_entries(
    path: &Path,
    repo_id: &str,
    add: impl FnOnce(Vec<String>) -> Result<(), String>,
) -> Result<usize, String> {
    let _guard = MIGRATING.lock().unwrap_or_else(PoisonError::into_inner);
    let raw = match fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(format!("读不了 {}：{error}", path.display())),
    };
    let entries = serde_json::from_str::<Vec<Value>>(&raw)
        .map_err(|error| format!("{} 不是播放列表：{error}", path.display()))?;
    let (mine, others): (Vec<_>, Vec<_>) = entries
        .into_iter()
        .filter(|entry| !text(entry, "path").is_empty())
        // 最早的列表不记资源库，归正在看的这一个。
        .partition(|entry| ["", repo_id].contains(&text(entry, "repoId")));
    if mine.is_empty() && !others.is_empty() {
        return Ok(0);
    }
    if !mine.is_empty() {
        let paths = mine
            .iter()
            .map(|entry| text(entry, "path").to_string())
            .collect();
        add(paths)?;
    }
    keep(path, &others)?;
    Ok(mine.len())
}

fn text<'a>(entry: &'a Value, key: &str) -> &'a str {
    entry.get(key).and_then(Value::as_str).unwrap_or("").trim()
}

/// 只留下还没转的条目。先写临时文件再换上去，中途断掉也不会留下半个文件。
fn keep(path: &Path, others: &[Value]) -> Result<(), String> {
    let failed = |error: std::io::Error| format!("改写 {} 失败：{error}", path.display());
    let backup = path.with_extension("json.bak");
    if !backup.exists() {
        fs::copy(path, &backup).map_err(failed)?;
    }
    if others.is_empty() {
        return fs::remove_file(path).map_err(failed);
    }
    let body = serde_json::to_string_pretty(others).map_err(|error| error.to_string())?;
    let draft = path.with_extension("json.tmp");
    fs::write(&draft, body + "\n").map_err(failed)?;
    fs::rename(&draft, path).map_err(failed)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    /// 自己的临时目录，测试结束后删掉。
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let folder = std::env::temp_dir().join(format!(
                "momobako-legacy-asmr-{name}-{}",
                std::process::id()
            ));
            fs::create_dir_all(&folder).expect("临时目录");
            Self(folder)
        }

        fn file(&self, body: &str) -> PathBuf {
            let path = self.0.join("asmr-playlist.json");
            fs::write(&path, body).expect("旧列表");
            path
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const MIXED: &str = r#"[
        {"repoId":"a","path":"w/2.mp3","title":"2"},
        {"repoId":"b","path":"x/1.mp3","title":"1"},
        {"repoId":"a","path":"w/1.mp3","title":"1"},
        {"repoId":"","path":"old.mp3"},
        {"repoId":"a","path":" "}
    ]"#;

    /// 每个资源库只转自己的条目，先后不变；轮到最后一个以后文件删掉，备份还是最初那一份。
    #[test]
    fn each_repository_takes_its_own_entries() {
        let folder = Folder::new("own");
        let path = folder.file(MIXED);
        let mut added = Vec::new();
        let moved = move_entries(&path, "a", |paths| {
            added = paths;
            Ok(())
        });
        assert_eq!(moved, Ok(3));
        assert_eq!(added, ["w/2.mp3", "w/1.mp3", "old.mp3"]);
        let left: Vec<Value> =
            serde_json::from_str(&fs::read_to_string(&path).expect("还有别的库")).expect("数组");
        assert_eq!(left.len(), 1);
        assert_eq!(text(&left[0], "path"), "x/1.mp3");

        let unexpected = |_| -> Result<(), String> { panic!("已经转过，不再加") };
        assert_eq!(move_entries(&path, "a", unexpected), Ok(0));
        assert_eq!(move_entries(&path, "b", |_| Ok(())), Ok(1));
        assert!(!path.exists());
        assert_eq!(
            fs::read_to_string(path.with_extension("json.bak")).expect("备份"),
            MIXED
        );
        assert_eq!(move_entries(&path, "b", unexpected), Ok(0));
    }

    /// 没加成、或者文件读不懂时，文件原样留着。
    #[test]
    fn a_failure_leaves_the_file_alone() {
        let folder = Folder::new("fail");
        let path = folder.file(MIXED);
        assert!(move_entries(&path, "a", |_| Err("资源库只读".into())).is_err());
        assert_eq!(fs::read_to_string(&path).expect("原文件"), MIXED);
        let path = folder.file("{");
        assert!(move_entries(&path, "a", |_| Ok(())).is_err());
        assert_eq!(fs::read_to_string(&path).expect("原文件"), "{");
    }
}
