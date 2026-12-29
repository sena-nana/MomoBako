//! Eagle 资源库里文件以外的东西写进资源库：文件夹保护、快捷入口、动作、标签组、智能文件夹、一件素材的几处位置，
//! 还有 Eagle 做好的缩略图。

use super::super::*;
use super::plan::*;
use super::source_adapter::{build_repository_actions, build_tag_groups};

pub(super) const EAGLE_IMPORTER_PLUGIN_SOURCE: &str = "eagle-importer";

/// 把导入计划的保护目录信息写入仓库。
pub(super) fn write_folder_metadata_records(
    tx: &Transaction<'_>,
    repo_id: &LibraryKey,
    folder_nodes: &[FolderNode],
    now: &str,
) -> Result<(), String> {
    for folder in flatten_folder_nodes(folder_nodes) {
        if !folder.protected && folder.password_tip.is_none() {
            continue;
        }
        tx.execute(
            r#"
            INSERT OR REPLACE INTO folder_metadata (repo_id, path, protected, password_tip, updated_at)
            VALUES (?1, ?2, ?3, ?4, ?5)
            "#,
            params![
                repo_id,
                folder.path,
                if folder.protected { 1 } else { 0 },
                folder.password_tip,
                now
            ],
        )
        .map_err(db_error)?;
    }
    Ok(())
}

/// 写入 Eagle 快捷入口。
pub(super) fn write_repository_shortcuts(
    tx: &Transaction<'_>,
    repo_id: &LibraryKey,
    shortcuts: &[RepositoryShortcutPlan],
    now: &str,
) -> Result<(), String> {
    for shortcut in shortcuts {
        tx.execute(
            r#"
            INSERT OR REPLACE INTO repository_shortcuts (
              shortcut_id, repo_id, label, target_kind, target_path, target_id, sort_order, created_at
            )
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
            "#,
            params![
                shortcut.shortcut_id,
                repo_id,
                shortcut.label,
                shortcut.target_kind,
                shortcut.target_path,
                shortcut.target_id,
                shortcut.sort_order,
                now
            ],
        )
        .map_err(db_error)?;
    }
    Ok(())
}

/// 写入 Eagle 动作与步骤。
pub(super) fn write_repository_actions(
    tx: &Transaction<'_>,
    repo_id: &LibraryKey,
    actions: &[RepositoryActionPlan],
    now: &str,
) -> Result<(), String> {
    let renames = tags::pointers(tx, repo_id).map_err(db_error)?;
    for mut action in build_repository_actions(actions, now) {
        renames.action(&mut action);
        tx.execute(
            r#"
            INSERT OR REPLACE INTO repository_actions (
              action_id, repo_id, source, source_action_id, name, status, enabled, raw_json,
              unsupported_reason, sort_order, created_at, updated_at
            )
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
            "#,
            params![
                action.action_id,
                repo_id,
                EAGLE_IMPORTER_PLUGIN_SOURCE,
                action.source_action_id,
                action.name,
                action.status,
                if action.enabled { 1 } else { 0 },
                action.raw.to_string(),
                action.unsupported_reason,
                action.sort_order,
                now,
                now
            ],
        )
        .map_err(db_error)?;

        for step in &action.steps {
            tx.execute(
                r#"
                INSERT OR REPLACE INTO repository_action_steps (
                  step_id, action_id, repo_id, step_kind, label, status, config_json, raw_json,
                  unsupported_reason, sort_order
                )
                VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                "#,
                params![
                    step.step_id,
                    action.action_id,
                    repo_id,
                    step.step_kind,
                    step.label,
                    step.status,
                    step.config.to_string(),
                    step.raw.to_string(),
                    step.unsupported_reason,
                    step.sort_order
                ],
            )
            .map_err(db_error)?;
        }
    }
    Ok(())
}

/// 写入标签组。
pub(super) fn write_tag_groups(
    tx: &Transaction<'_>,
    repo_id: &LibraryKey,
    plans: &[TagGroupPlan],
    now: &str,
) -> Result<(), String> {
    let mut groups = build_tag_groups(plans);
    let renames = tags::pointers(tx, repo_id).map_err(db_error)?;
    renames.groups(&mut groups);
    for (group, plan) in groups.iter().zip(plans) {
        tx.execute(
            r#"
            INSERT OR REPLACE INTO tag_groups (tag_group_id, repo_id, name, sort_order, created_at, updated_at)
            VALUES (?1, ?2, ?3, ?4, ?5, ?6)
            "#,
            params![group.tag_group_id, repo_id, group.name, plan.sort_order, now, now],
        )
        .map_err(db_error)?;
        for (index, tag) in group.tags.iter().enumerate() {
            tx.execute(
                r#"
                INSERT OR REPLACE INTO tag_group_members (
                  tag_group_id, repo_id, tag, normalized_tag, sort_order
                )
                VALUES (?1, ?2, ?3, ?4, ?5)
                "#,
                params![
                    group.tag_group_id,
                    repo_id,
                    tag,
                    tag.to_lowercase(),
                    index as i64
                ],
            )
            .map_err(db_error)?;
        }
    }
    Ok(())
}

/// 写入智能文件夹。
pub(super) fn write_smart_folders(
    tx: &Transaction<'_>,
    repo_id: &LibraryKey,
    smart_folders: &[SmartFolderPlan],
    now: &str,
) -> Result<(), String> {
    let renames = tags::pointers(tx, repo_id).map_err(db_error)?;
    let folders = smart_folders.iter().map(|plan| {
        let mut folder = plan.record(repo_id.repo_id(), now);
        renames.condition(&mut folder.query.condition);
        folder
    });
    save_smart_folders(tx, repo_id, folders.collect()).map_err(db_error)
}

/// 同一件素材放在几个文件夹里的，记成一组：主要的那处和另外几处。
pub(super) fn write_alias_group(
    tx: &Transaction<'_>,
    repo_id: &LibraryKey,
    eagle_asset_id: &str,
    primary: (&str, &str),
    aliases: &[(String, Option<String>)],
    now: &str,
) -> Result<(), String> {
    let group_id = format!(
        "alias-{}",
        sha256_hex(&[repo_id.as_bytes(), eagle_asset_id.as_bytes()])
    );
    tx.execute(
        r#"
        INSERT OR REPLACE INTO asset_alias_groups (alias_group_id, repo_id, source, created_at, updated_at)
        VALUES (?1, ?2, ?3, ?4, ?4)
        "#,
        params![group_id, repo_id, EAGLE_IMPORTER_PLUGIN_SOURCE, now],
    )
    .map_err(db_error)?;
    let aliases = aliases
        .iter()
        .filter_map(|(path, asset_id)| Some((path.as_str(), asset_id.as_deref()?, "alias")));
    for (path, asset_id, role) in std::iter::once((primary.0, primary.1, "primary")).chain(aliases)
    {
        tx.execute(
            r#"
            INSERT OR REPLACE INTO asset_alias_members (
              alias_group_id, repo_id, asset_id, path, role, created_at
            )
            VALUES (?1, ?2, ?3, ?4, ?5, ?6)
            "#,
            params![group_id, repo_id, asset_id, path, role, now],
        )
        .map_err(db_error)?;
    }
    Ok(())
}

/// 用 Eagle 做好的缩略图，不用再生成一遍。没有也不要紧，用到时会自己生成。
pub(super) fn keep_thumbnail(
    tx: &Transaction<'_>,
    repo: &RepositoryRecord,
    thumbnail_root: &Path,
    source: &Path,
    path: &str,
    asset_id: &str,
) -> Result<(), String> {
    let (repo_id, root) = (&repo.library, &repo.summary.path);
    let folder = thumbnail_root.join(thumbnail_repository_dir_name(repo_id, root));
    let name = thumbnail_file_name(repo_id, root, path, "file", "eagle");
    let extension = source.extension().unwrap_or_default().to_ascii_lowercase();
    let target = folder.join(name).with_extension(extension);
    fs::create_dir_all(&folder).map_err(io_error)?;
    fs::copy(source, &target).map_err(io_error)?;
    let target = target.to_string_lossy();
    upsert_entry_thumbnail_record(tx, repo_id, path, "file", &target, false).map_err(db_error)?;
    asset_store::set_asset_thumbnail(tx, asset_id, Some(&target)).map_err(db_error)
}
