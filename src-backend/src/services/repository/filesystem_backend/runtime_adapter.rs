//! 基于插件运行时的文件系统后端适配器实现。

use super::*;
use paging::{Listed, StateEntry};

impl FileSystemBackendAdapter for RuntimeFileSystemBackendAdapter {
    fn ensure_attachable(
        &self,
        repo_root: &Path,
        config: &serde_json::Value,
    ) -> Result<(), String> {
        plugin_catalog(&self.service_root).call(
            &self.plugin_id,
            "filesystem.ensureAttachable",
            serde_json::json!({
                "repoRoot": repo_root,
                "config": config,
            }),
        )?;
        Ok(())
    }

    fn prepare_repository_root(
        &self,
        repo_root: &Path,
        config: &serde_json::Value,
    ) -> Result<(), String> {
        plugin_catalog(&self.service_root).call(
            &self.plugin_id,
            "filesystem.prepareRepositoryRoot",
            serde_json::json!({
                "repoRoot": repo_root,
                "config": config,
            }),
        )?;
        Ok(())
    }

    fn list_files(
        &self,
        repo_root: &Path,
        config: &serde_json::Value,
        cancellation: &dyn CancellationCheck,
    ) -> Result<Vec<DiscoveredFile>, String> {
        let request = serde_json::json!({ "repoRoot": repo_root, "config": config });
        let method = "filesystem.listFiles";
        let path: fn(&BackendDiscoveredFile) -> Option<&str> =
            |file| Some(file.relative_path.as_str());
        let files = match self.list(method, request, cancellation, path)? {
            Listed::Whole(files) => serde_json::from_value(files).map_err(json_error)?,
            Listed::Pages(files) => files,
        };
        files
            .into_iter()
            .map(|file| file.into_discovered_file(repo_root))
            .collect()
    }

    fn list_tree(
        &self,
        repo_root: &Path,
        config: &serde_json::Value,
        cancellation: &dyn CancellationCheck,
    ) -> Result<Vec<FileTreeNode>, String> {
        let request = serde_json::json!({ "repoRoot": repo_root, "config": config });
        let path: fn(&FileTreeNode) -> Option<&str> = |node| Some(node.path.as_str());
        match self.list("filesystem.listTree", request, cancellation, path)? {
            Listed::Whole(tree) => serde_json::from_value(tree).map_err(json_error),
            Listed::Pages(flat) => paging::tree_from_flat(flat),
        }
    }

    fn list_directory_entries(
        &self,
        repo_root: &Path,
        directory_path: &str,
        config: &serde_json::Value,
    ) -> Result<Vec<FileSystemEntry>, String> {
        let request = serde_json::json!({
            "repoRoot": repo_root,
            "directoryPath": directory_path,
            "config": config,
        });
        let method = "filesystem.listDirectory";
        let path: fn(&FileSystemEntry) -> Option<&str> = |entry| Some(entry.path.as_str());
        let listed =
            paging::from_the_start(|| self.list(method, request.clone(), &NeverCancelled, path))?;
        match listed {
            Listed::Whole(entries) => serde_json::from_value(entries).map_err(json_error),
            Listed::Pages(entries) => Ok(entries),
        }
    }

    /// 插件装满一批就停的，从它说的位置接着取，直到凑满 `limit` 条。
    fn list_directory_entries_page(
        &self,
        repo_root: &Path,
        directory_path: &str,
        offset: usize,
        limit: usize,
        config: &serde_json::Value,
    ) -> Result<DirectoryPageResult, String> {
        let end = offset.saturating_add(limit);
        let mut entries = Vec::new();
        let mut at = offset;
        loop {
            let response = plugin_catalog(&self.service_root).call(
                &self.plugin_id,
                "filesystem.listDirectoryPage",
                serde_json::json!({
                    "repoRoot": repo_root,
                    "directoryPath": directory_path,
                    "offset": at,
                    "limit": end - at,
                    "config": config,
                }),
            );
            let page = match response {
                Ok(value) => {
                    serde_json::from_value::<DirectoryPageReply>(value).map_err(json_error)?
                }
                Err(error) if is_unsupported_filesystem_backend_method(&error) => {
                    let entries = self.list_directory_entries(repo_root, directory_path, config)?;
                    let total_entries = entries.len();
                    return Ok(DirectoryPageResult {
                        entries: entries.into_iter().skip(offset).take(limit).collect(),
                        total_entries,
                    });
                }
                Err(error) => return Err(error),
            };
            let taken = at + page.entries.len();
            entries.extend(page.entries);
            match page.next_offset {
                Some(next) if next < end => {
                    if next != taken || next == at {
                        return Err(format!(
                            "{} 的 filesystem.listDirectoryPage 从第 {at} 条取到第 {taken} 条，\
                             却说要从第 {next} 条接着取",
                            self.plugin_id
                        ));
                    }
                    at = next;
                }
                _ => {
                    return Ok(DirectoryPageResult {
                        entries,
                        total_entries: page.total_entries,
                    });
                }
            }
        }
    }

    fn create_directory(
        &self,
        repo_root: &Path,
        parent_path: &str,
        name: &str,
        config: &serde_json::Value,
    ) -> Result<(), String> {
        plugin_catalog(&self.service_root).call(
            &self.plugin_id,
            "filesystem.createDirectory",
            serde_json::json!({
                "repoRoot": repo_root,
                "parentPath": parent_path,
                "name": name,
                "config": config,
            }),
        )?;
        Ok(())
    }

    fn create_file(
        &self,
        repo_root: &Path,
        parent_path: &str,
        name: &str,
        config: &serde_json::Value,
    ) -> Result<(), String> {
        plugin_catalog(&self.service_root).call(
            &self.plugin_id,
            "filesystem.createFile",
            serde_json::json!({
                "repoRoot": repo_root,
                "parentPath": parent_path,
                "name": name,
                "config": config,
            }),
        )?;
        Ok(())
    }

    fn stat_entry(
        &self,
        repo_root: &Path,
        entry_path: &str,
        config: &serde_json::Value,
    ) -> Result<FileSystemEntry, String> {
        let response = plugin_catalog(&self.service_root).call(
            &self.plugin_id,
            "filesystem.statEntry",
            serde_json::json!({
                "repoRoot": repo_root,
                "entryPath": entry_path,
                "config": config,
            }),
        )?;
        serde_json::from_value(response).map_err(json_error)
    }

    fn rename_entry(
        &self,
        repo_root: &Path,
        source_path: &str,
        new_name: &str,
        config: &serde_json::Value,
    ) -> Result<FileSystemEntry, String> {
        let response = plugin_catalog(&self.service_root).call(
            &self.plugin_id,
            "filesystem.renameEntry",
            serde_json::json!({
                "repoRoot": repo_root,
                "sourcePath": source_path,
                "newName": new_name,
                "config": config,
            }),
        )?;
        serde_json::from_value(response).map_err(json_error)
    }

    fn move_entry(
        &self,
        repo_root: &Path,
        source_path: &str,
        target_parent_path: &str,
        config: &serde_json::Value,
    ) -> Result<FileSystemEntry, String> {
        let response = plugin_catalog(&self.service_root).call(
            &self.plugin_id,
            "filesystem.moveEntry",
            serde_json::json!({
                "repoRoot": repo_root,
                "sourcePath": source_path,
                "targetParentPath": target_parent_path,
                "config": config,
            }),
        )?;
        serde_json::from_value(response).map_err(json_error)
    }

    fn delete_entry(
        &self,
        repo_root: &Path,
        entry_path: &str,
        recursive: bool,
        config: &serde_json::Value,
    ) -> Result<(), String> {
        plugin_catalog(&self.service_root).call(
            &self.plugin_id,
            "filesystem.deleteEntry",
            serde_json::json!({
                "repoRoot": repo_root,
                "entryPath": entry_path,
                "recursive": recursive,
                "config": config,
            }),
        )?;
        Ok(())
    }

    fn describe_repository_state(
        &self,
        repo_root: &Path,
        config: &serde_json::Value,
        cancellation: &dyn CancellationCheck,
    ) -> Result<SourceRepositoryStateSnapshot, String> {
        let request = serde_json::json!({ "repoRoot": repo_root, "config": config });
        let method = "filesystem.describeRepositoryState";
        let state = match self.list(method, request, cancellation, |_: &StateEntry| None)? {
            Listed::Whole(state) => state,
            Listed::Pages(entries) => paging::gather_state(entries)?,
        };
        serde_json::from_value(state).map_err(json_error)
    }

    fn write_asset_metadata(
        &self,
        repo_root: &Path,
        path: &str,
        shared_asset_id: Option<&str>,
        metadata: &BTreeMap<String, serde_json::Value>,
        previous_metadata: &BTreeMap<String, serde_json::Value>,
        operation: &str,
        config: &serde_json::Value,
    ) -> Result<(), String> {
        plugin_catalog(&self.service_root).call(
            &self.plugin_id,
            "filesystem.writeAssetMetadata",
            serde_json::json!({
                "repoRoot": repo_root,
                "path": path,
                "sharedAssetId": shared_asset_id,
                "metadata": metadata,
                "previousMetadata": previous_metadata,
                "operation": operation,
                "config": config,
            }),
        )?;
        Ok(())
    }

    /// 装得进一次请求的整份发，装不下的分批发，插件收到最后一批才写。不支持分批的再整份发一次，超限时
    /// 交回原因，不会悄悄少写。
    fn write_repository_state(
        &self,
        repo_root: &Path,
        state: &SourceRepositoryStateSnapshot,
        config: &serde_json::Value,
    ) -> Result<(), String> {
        let method = "filesystem.writeRepositoryState";
        let lists = serde_json::json!({
            "directoryMetadataByPath": &state.directory_metadata_by_path,
            "quickAccess": &state.quick_access,
            "tagGroups": &state.tag_groups,
            "smartFolders": &state.smart_folders,
            "repositoryActions": &state.repository_actions,
        });
        let parts = paging::state_parts(&lists);
        let oversized = parts.as_ref().is_none_or(|parts| parts.len() > 1);
        if oversized {
            // 本来就不收仓库状态的来源，装不装得下都不关它的事。
            if !crate::services::mutsuki_host::plugin_provides(&self.plugin_id, method) {
                return Err(format!("unsupported method: {method}"));
            }
            match self.write_state_parts(repo_root, parts.unwrap_or_default(), config) {
                Err(error) if is_unsupported_filesystem_backend_method(&error) => {}
                result => return result,
            }
        }
        let mut request = lists;
        request["repoRoot"] = serde_json::json!(repo_root);
        request["config"] = config.clone();
        plugin_catalog(&self.service_root)
            .call(&self.plugin_id, method, request)
            .map(drop)
            .map_err(|error| {
                if !oversized || is_unsupported_filesystem_backend_method(&error) {
                    return error;
                }
                format!("仓库状态太大，这个来源插件又不能分批写，没有保存：{error}")
            })
    }
}

/// `filesystem.listDirectoryPage` 的答复。
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DirectoryPageReply {
    entries: Vec<FileSystemEntry>,
    total_entries: usize,
    #[serde(default)]
    next_offset: Option<usize>,
}

impl RuntimeFileSystemBackendAdapter {
    fn list<T: serde::de::DeserializeOwned>(
        &self,
        method: &str,
        request: serde_json::Value,
        cancellation: &dyn CancellationCheck,
        key: fn(&T) -> Option<&str>,
    ) -> Result<Listed<T>, String> {
        let call =
            |request| plugin_catalog(&self.service_root).call(&self.plugin_id, method, request);
        paging::list(&self.plugin_id, method, &request, cancellation, key, call)
    }

    /// 依次发出各批。有一条自己就装不下、没法分的，当作插件不支持。
    fn write_state_parts(
        &self,
        repo_root: &Path,
        parts: Vec<Vec<StateEntry>>,
        config: &serde_json::Value,
    ) -> Result<(), String> {
        let method = "filesystem.writeRepositoryStatePart";
        if parts.is_empty() {
            return Err(format!("unsupported method: {method}"));
        }
        let write_id = operation::unique_suffix(&self.plugin_id);
        let last = parts.len() - 1;
        let catalog = plugin_catalog(&self.service_root);
        for (index, entries) in parts.into_iter().enumerate() {
            catalog.call(
                &self.plugin_id,
                method,
                serde_json::json!({
                    "repoRoot": repo_root,
                    "config": config,
                    "writeId": write_id,
                    "index": index,
                    "last": index == last,
                    "entries": entries,
                }),
            )?;
        }
        Ok(())
    }
}
