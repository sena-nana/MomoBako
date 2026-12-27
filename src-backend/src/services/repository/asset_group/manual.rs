//! 用户手动合成的组：算出一次改动要写给哪些素材、写什么。

use super::*;

/// 算好的一次手动组改动：写给每个素材的值，空是离开现在的组。
pub(in super::super) struct ManualGroupWrite {
    value: serde_json::Value,
    /// 同组的都走了、只剩自己的素材：一起离开，不留下看不见又拆不掉的组。
    alone: HashSet<String>,
}

impl ManualGroupWrite {
    /// 查清楚要改哪些素材、写什么。给了 `id` 时把它在整个资源库里的成员都加进 `asset_ids`。
    pub(in super::super) fn resolve(
        connection: &Connection,
        repo_id: &LibraryKey,
        change: ManualGroupChange,
        asset_ids: &mut Vec<String>,
    ) -> Result<Self, String> {
        let title = match change.title.as_deref().map(str::trim) {
            Some("") => return Err("组名不能为空".to_string()),
            title => title.map(str::to_string),
        };
        let mut groups: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (asset_id, _, value) in
            load_field_values(connection, repo_id, None, MANUAL_GROUP_KEY).map_err(db_error)?
        {
            if let Some(id) = field_text(MANUAL_GROUP_KEY, &value) {
                groups.entry(id).or_default().push(asset_id);
            }
        }
        if let Some(id) = &change.id {
            let members = groups
                .remove(id)
                .ok_or_else(|| format!("manual group not found: {id}"))?;
            asset_ids.extend(members);
        }
        // 写一个多归属成员会连着写它的全部别名，所以都按文件数，别名算同一个。
        let aliases = load_alias_groups(connection, repo_id).map_err(db_error)?;
        let file = |asset_id: &String| aliases.get(asset_id).unwrap_or(asset_id).clone();
        let moved = asset_ids.iter().map(file).collect::<HashSet<_>>();
        let mut alone = HashSet::new();
        for members in groups.into_values() {
            let leaving = members
                .iter()
                .any(|asset_id| moved.contains(&file(asset_id)));
            let mut left = members
                .into_iter()
                .map(|asset_id| (file(&asset_id), asset_id))
                .filter(|(file, _)| !moved.contains(file))
                .collect::<BTreeMap<_, _>>();
            if leaving && left.len() == 1 {
                alone.extend(left.pop_first().map(|(_, asset_id)| asset_id));
            }
        }
        let Some(title) = title else {
            asset_ids.extend(alone.iter().cloned());
            return Ok(Self {
                value: serde_json::Value::Null,
                alone,
            });
        };
        let id = match change.id {
            Some(id) => id,
            None if moved.len() < 2 => {
                return Err("至少要两个文件才能合成一组".to_string());
            }
            None => new_group_id()?,
        };
        asset_ids.extend(alone.iter().cloned());
        Ok(Self {
            value: serde_json::json!({ "id": id, "title": title }),
            alone,
        })
    }

    /// 和现状一样时没有要写的。
    pub(in super::super) fn patch(
        &self,
        asset_id: &str,
        current: &BTreeMap<String, serde_json::Value>,
    ) -> Option<(String, serde_json::Value)> {
        let value = if self.alone.contains(asset_id) {
            &serde_json::Value::Null
        } else {
            &self.value
        };
        let now = current
            .get(MANUAL_GROUP_KEY)
            .unwrap_or(&serde_json::Value::Null);
        (now != value).then(|| (MANUAL_GROUP_KEY.to_string(), value.clone()))
    }
}

/// 新组的编号：16 个随机字节。
fn new_group_id() -> Result<String, String> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).map_err(|error| format!("组的编号没有生成：{error}"))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// 多归属成员各自的别名组编号，没有别名的不在里面。
fn load_alias_groups(
    connection: &Connection,
    repo_id: &LibraryKey,
) -> Result<HashMap<String, String>, rusqlite::Error> {
    let mut stmt = connection
        .prepare("SELECT asset_id, alias_group_id FROM asset_alias_members WHERE repo_id = ?1")?;
    let rows = stmt.query_map(params![repo_id], |row| Ok((row.get(0)?, row.get(1)?)))?;
    rows.collect()
}
