//! 操作记录的表怎么升级：旧整理计划转成操作，以前没有的组号补上。

use super::*;

/// 把 `organize_plans`、`organize_steps` 搬进新表。没有旧表时什么也不做。
///
/// 旧步骤里素材编号和起点都空着的是新建文件夹。计划编号照旧，没做完的接着能继续或退回，做完的还能整批退回。
pub(in super::super) fn convert_organize_plans(
    connection: &Connection,
) -> Result<(), rusqlite::Error> {
    let exists = connection.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'organize_plans')",
        [],
        |row| row.get::<_, bool>(0),
    )?;
    if !exists {
        return Ok(());
    }
    connection.execute_batch(
        r#"
        INSERT OR IGNORE INTO operations (
          operation_id, repo_id, sequence, kind, summary, note, detail, actor, session_id, state,
          undone_sequence, created_at, updated_at
        )
        SELECT plan_id, repo_id,
               (SELECT COALESCE(MAX(sequence), 0) FROM operations)
                 + ROW_NUMBER() OVER (ORDER BY created_at, plan_id),
               'organize',
               '按模板整理 ' || (
                 SELECT COUNT(DISTINCT asset_id) FROM organize_steps step
                 WHERE step.plan_id = plan.plan_id AND asset_id != ''
               ) || ' 项',
               NULL, template, 'ui', NULL, status,
               CASE status WHEN 'undone' THEN 0 END, created_at, updated_at
        FROM organize_plans plan;

        INSERT OR IGNORE INTO operation_items (
          operation_id, position, what, target, before_json, after_json, state, error
        )
        SELECT plan_id, step_index,
               CASE asset_id WHEN '' THEN 'emptyFolder' ELSE 'file' END,
               asset_id,
               CASE WHEN asset_id != '' THEN json_object('path', json_object('path', from_path)) END,
               json_object('path', json_object('path', to_path)),
               status, error
        FROM organize_steps;

        DROP TABLE organize_steps;
        DROP TABLE organize_plans;
        "#,
    )
}

/// 一组里留下来接东西的那个文件，登记时有多大、什么时候改的。重做和断电恢复先看它还在不在、变没变。
const GROUPS_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS operation_groups (
  operation_id TEXT NOT NULL,
  group_number INTEGER NOT NULL,
  asset_id TEXT NOT NULL,
  size_bytes INTEGER NOT NULL,
  modified_at TEXT NOT NULL,
  PRIMARY KEY(operation_id, group_number),
  FOREIGN KEY(operation_id) REFERENCES operations(operation_id) ON DELETE CASCADE
);
"#;

/// 组号那一列和 `operation_groups` 是不是都在。
pub(in super::super) fn has_group_parts(connection: &Connection) -> Result<bool, rusqlite::Error> {
    let table = connection
        .prepare_cached(
            "SELECT EXISTS (
               SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'operation_groups'
             )",
        )?
        .query_row([], |row| row.get(0))?;
    Ok(table && has_group_column(connection)?)
}

fn has_group_column(connection: &Connection) -> Result<bool, rusqlite::Error> {
    connection
        .prepare_cached(
            "SELECT EXISTS (
               SELECT 1 FROM pragma_table_info('operation_items') WHERE name = 'group_number'
             )",
        )?
        .query_row([], |row| row.get(0))
}

/// 补上分组用的。以前登记的都不分组。
pub(in super::super) fn add_group_parts(connection: &Connection) -> Result<(), rusqlite::Error> {
    if !has_group_column(connection)? {
        connection.execute(
            "ALTER TABLE operation_items ADD COLUMN group_number INTEGER",
            [],
        )?;
    }
    connection.execute_batch(GROUPS_SQL)
}
