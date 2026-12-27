//! 旧整理计划转成操作。旧表是开发中的版本建的，转完就删。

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
