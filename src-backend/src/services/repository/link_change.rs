//! 批量改来源网址：把网址里的一段换掉、写成一个网址，或者去掉。改之前能先看会改成什么样。
//!
//! 素材的来源网址是用户能改的 `link` 和收进来时记的 `sourceUrl`，两个可能都有；`moreSourceUrls` 是同一件从别处又收到时记的，
//! `originReferrer` 是当时的网页。换一段和去掉时四样一起改；写成一个网址时只写前两样里有的，都没有就写进 `link`。

use super::*;

const LINK: &str = "link";
const SOURCE_URL: &str = "sourceUrl";
const PAGE_URL: &str = "originReferrer";
const MORE_SOURCE_URLS: &str = "moreSourceUrls";
/// 记着网址的字段，前面的先给人看。最后一个是列表，别的只装一个。
const KEYS: [&str; 4] = [LINK, SOURCE_URL, PAGE_URL, MORE_SOURCE_URLS];
const SINGLE: [&str; 3] = [LINK, SOURCE_URL, PAGE_URL];
const MAX_SAMPLES: usize = 50;

type Metadata = BTreeMap<String, serde_json::Value>;

/// 请求本身写错了的，动手以前就拒绝。
pub(super) fn check(change: &LinkChange) -> Result<(), String> {
    match change {
        LinkChange::Replace { from, .. } if from.is_empty() => {
            Err("要换掉的那段网址是空的".to_string())
        }
        LinkChange::Set { address, .. } => web_address(address).map(drop),
        LinkChange::Replace { .. } | LinkChange::Clear => Ok(()),
    }
}

/// 一件素材要写的字段；没有要改的是空的，换出来的不是网址时整件不改。
pub(super) fn patch(change: &LinkChange, current: &Metadata) -> Result<Metadata, String> {
    let mut patch = Metadata::new();
    match change {
        LinkChange::Replace { from, to } => {
            let replaced = |value: &serde_json::Value| match value.as_str() {
                Some(text) if text.contains(from.as_str()) => {
                    web_address(&text.replace(from.as_str(), to)).map(Some)
                }
                _ => Ok(None),
            };
            for key in SINGLE {
                if let Some(next) = current.get(key).map(replaced).transpose()?.flatten() {
                    patch.insert(key.to_string(), next.into());
                }
            }
            let next = more_addresses(current)
                .iter()
                .map(|value| Ok(replaced(value)?.map_or_else(|| value.clone(), Into::into)))
                .collect::<Result<Vec<serde_json::Value>, String>>()?;
            if !next.is_empty() {
                patch.insert(MORE_SOURCE_URLS.to_string(), next.into());
            }
        }
        LinkChange::Set {
            address,
            add_missing,
        } => {
            let address = web_address(address)?;
            let mut keys = vec![LINK, SOURCE_URL];
            keys.retain(|key| shown(current, key).is_some());
            if keys.is_empty() && *add_missing {
                keys.push(LINK);
            }
            for key in keys {
                patch.insert(key.to_string(), address.clone().into());
            }
        }
        LinkChange::Clear => {
            for key in SINGLE {
                if shown(current, key).is_some() {
                    patch.insert(key.to_string(), "".into());
                }
            }
            if !more_addresses(current).is_empty() {
                patch.insert(MORE_SOURCE_URLS.to_string(), serde_json::json!([]));
            }
        }
    }
    patch.retain(|key, value| current.get(key) != Some(value));
    Ok(patch)
}

/// 看看会改成什么样，不写任何东西。多归属的一组改一次就都改了，只算一件。
pub(super) fn preview(
    state: &RepositoryState,
    request: LinkChangePreviewRequest,
) -> Result<LinkChangePreview, String> {
    check(&request.link)?;
    let (repo, mut connection) = revision::open_repository(state, &request.repo_id)?;
    let tx = connection.transaction().map_err(db_error)?;
    let mut preview = LinkChangePreview::default();
    let mut seen = HashSet::new();
    for asset_id in request.asset_ids {
        if !seen.insert(asset_id.clone()) {
            continue;
        }
        let current = addresses(&tx, &repo.library, &asset_id).map_err(db_error)?;
        let changed = patch(&request.link, &current);
        match &changed {
            Ok(patch) if patch.is_empty() => preview.unchanged += 1,
            Ok(_) => {
                preview.changed += 1;
                let aliases = load_alias_member_asset_ids(&tx, &repo.library, &asset_id);
                seen.extend(aliases.map_err(db_error)?);
            }
            Err(_) => preview.refused += 1,
        }
        if preview.samples.len() < MAX_SAMPLES {
            preview.samples.push(sample(asset_id, &current, changed));
        }
    }
    Ok(preview)
}

/// 一件改前改后的样子：给人看的是改动里排最前的那个网址，不动的是它自己排最前的。
fn sample(
    asset_id: String,
    current: &Metadata,
    changed: Result<Metadata, String>,
) -> LinkChangeSample {
    let first = |metadata: &Metadata| KEYS.into_iter().find(|key| shown(metadata, key).is_some());
    let (key, patch, error) = match changed {
        Ok(patch) if patch.is_empty() => (first(current), current.clone(), None),
        Ok(patch) => {
            let key = KEYS.into_iter().find(|key| patch.contains_key(*key));
            (key, patch, None)
        }
        Err(error) => (first(current), Metadata::new(), Some(error)),
    };
    LinkChangeSample {
        asset_id,
        before: key.and_then(|key| shown(current, key)),
        after: key.and_then(|key| shown(&patch, key)),
        error,
    }
}

/// 只读记着网址的那几个字段。
fn addresses(
    connection: &Connection,
    repo_id: &LibraryKey,
    asset_id: &str,
) -> Result<Metadata, rusqlite::Error> {
    let mut stmt = connection.prepare_cached(
        "SELECT m.key, m.value_json FROM assets a JOIN metadata m ON m.asset_id = a.asset_id
         WHERE a.asset_id = ?1 AND a.repo_id = ?2 AND m.key IN (?3, ?4, ?5, ?6)",
    )?;
    let [link, source, page, more] = KEYS;
    let rows = stmt.query_map(
        params![asset_id, repo_id, link, source, page, more],
        |row| {
            let value: String = row.get(1)?;
            Ok((
                row.get(0)?,
                serde_json::from_str(&value).unwrap_or_default(),
            ))
        },
    )?;
    rows.collect()
}

/// 这个字段里给人看的网址，列表看第一个；空的没有。
fn shown(metadata: &Metadata, key: &str) -> Option<String> {
    let value = metadata.get(key)?;
    let text = value.as_str().or_else(|| value.get(0)?.as_str())?.trim();
    (!text.is_empty()).then(|| text.to_string())
}

fn more_addresses(metadata: &Metadata) -> &[serde_json::Value] {
    metadata
        .get(MORE_SOURCE_URLS)
        .and_then(serde_json::Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
}

/// 只收 http(s) 网址，照用户写的存，只去掉首尾空白。
fn web_address(text: &str) -> Result<String, String> {
    let text = text.trim();
    let valid = reqwest::Url::parse(text)
        .is_ok_and(|url| matches!(url.scheme(), "http" | "https") && url.has_host());
    if valid {
        Ok(text.to_string())
    } else {
        Err(format!("「{text}」不是网址，要以 http:// 或 https:// 开头"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metadata(value: serde_json::Value) -> Metadata {
        serde_json::from_value(value).expect("metadata")
    }

    fn replace(from: &str, to: &str) -> LinkChange {
        LinkChange::Replace {
            from: from.into(),
            to: to.into(),
        }
    }

    fn set(address: &str, add_missing: bool) -> LinkChange {
        LinkChange::Set {
            address: address.into(),
            add_missing,
        }
    }

    #[test]
    fn a_part_is_replaced_in_every_address_that_has_it() {
        let current = metadata(serde_json::json!({
            "link": "https://old.test/2041",
            "sourceUrl": "https://cdn.test/a.png",
            "originReferrer": "https://old.test/list",
            "moreSourceUrls": ["https://b.test/1", "https://old.test/2"],
            "comment": "old.test 上看到的"
        }));
        let patch = patch(&replace("old.test", "new.test/works"), &current).unwrap();
        assert_eq!(
            patch,
            metadata(serde_json::json!({
                "link": "https://new.test/works/2041",
                "originReferrer": "https://new.test/works/list",
                "moreSourceUrls": ["https://b.test/1", "https://new.test/works/2"]
            }))
        );
    }

    #[test]
    fn a_result_that_is_no_web_address_changes_nothing() {
        let current = metadata(serde_json::json!({
            "link": "https://a.test/1", "sourceUrl": "https://b.test/1"
        }));
        assert!(patch(&replace("https://a", "ftp://a"), &current).is_err());
        for address in ["", "a.test", "javascript:alert(1)", "http://"] {
            assert!(check(&set(address, true)).is_err(), "{address}");
        }
        assert!(check(&replace("", "x")).is_err());
    }

    #[test]
    fn one_address_goes_where_the_asset_keeps_it() {
        let written = |current, add| {
            let patch = patch(&set(" https://n.test ", add), &metadata(current)).unwrap();
            patch.into_keys().collect::<Vec<_>>()
        };
        let collected = serde_json::json!({ "link": "", "sourceUrl": "https://a.test" });
        assert_eq!(written(collected, true), ["sourceUrl"]);
        let blank = serde_json::json!({ "link": "" });
        assert!(written(blank.clone(), false).is_empty());
        assert_eq!(written(blank, true), ["link"]);
        let same = serde_json::json!({ "link": "https://n.test" });
        assert!(written(same, true).is_empty());
    }

    #[test]
    fn clearing_leaves_no_trace_of_where_it_came_from() {
        let current = metadata(serde_json::json!({
            "link": "", "sourceUrl": "https://a.test", "originReferrer": "https://a.test/list",
            "moreSourceUrls": ["https://b.test"]
        }));
        let patch = patch(&LinkChange::Clear, &current).unwrap();
        let left = metadata(serde_json::json!({
            "sourceUrl": "", "originReferrer": "", "moreSourceUrls": []
        }));
        assert_eq!(patch, left);
    }
}
