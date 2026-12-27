//! 来历和标签：写成普通的元数据字段，别的地方照常能看、能搜、能改。

use super::*;

pub(super) const SOURCE_URL: &str = "sourceUrl";
pub(in super::super) const PAGE_URL: &str = "originReferrer";
const MORE_SOURCE_URLS: &str = "moreSourceUrls";
const COLLECTED_BY: &str = "collectedBy";
const COLLECTED_AT: &str = "collectedAt";
pub(super) const EXTRACTED_FROM: &str = "extractedFrom";
const TAGS: &str = "tagGroups";

type Metadata = BTreeMap<String, serde_json::Value>;

/// 新收进来的一件要写的：带来的字段照写，标签加在它已有的后面，再记下怎么收的、什么时候收的。
pub(super) fn for_new(
    current: &Metadata,
    incoming: &Metadata,
    tags: &[String],
    collected_by: &str,
    collected_at: &str,
) -> Metadata {
    let mut patch = incoming.clone();
    patch.insert(COLLECTED_BY.to_string(), serde_json::json!(collected_by));
    patch.insert(COLLECTED_AT.to_string(), serde_json::json!(collected_at));
    let brought = metadata_tags_from_tag_groups(patch.remove(TAGS).as_ref());
    if let Some(tags) = added_tags(current, tags.iter().chain(&brought)) {
        patch.insert(TAGS.to_string(), tags);
    }
    patch
}

/// 并到库里已有的那件上：标签补上没有的，来历只填空着的；它已经记着别的网址时，新网址排在后面。
/// 怎么收的、什么时候收的是它自己的事，不改。
pub(super) fn for_existing(current: &Metadata, incoming: &Metadata, tags: &[String]) -> Metadata {
    let mut patch = Metadata::new();
    for (key, value) in incoming.iter().filter(|(key, _)| *key != TAGS) {
        if is_vacant(current.get(key)) {
            patch.insert(key.clone(), value.clone());
        } else if key == SOURCE_URL && current.get(key) != Some(value) {
            let mut urls = list(current.get(MORE_SOURCE_URLS));
            if !urls.contains(value) {
                urls.push(value.clone());
                patch.insert(MORE_SOURCE_URLS.to_string(), serde_json::Value::Array(urls));
            }
        }
    }
    let brought = metadata_tags_from_tag_groups(incoming.get(TAGS));
    if let Some(tags) = added_tags(current, tags.iter().chain(&brought)) {
        patch.insert(TAGS.to_string(), tags);
    }
    patch
}

fn is_vacant(value: Option<&serde_json::Value>) -> bool {
    match value {
        None | Some(serde_json::Value::Null) => true,
        Some(serde_json::Value::String(text)) => text.trim().is_empty(),
        Some(serde_json::Value::Array(items)) => items.is_empty(),
        Some(_) => false,
    }
}

fn list(value: Option<&serde_json::Value>) -> Vec<serde_json::Value> {
    value
        .and_then(serde_json::Value::as_array)
        .cloned()
        .unwrap_or_default()
}

/// 加上还没有的标签；都有了就是空的。
fn added_tags<'t>(
    current: &Metadata,
    tags: impl Iterator<Item = &'t String>,
) -> Option<serde_json::Value> {
    let known = current.get(TAGS);
    let mut seen = metadata_tags_from_tag_groups(known)
        .iter()
        .map(|tag| tag.to_lowercase())
        .collect::<HashSet<_>>();
    let new = tags
        .map(|tag| tag.trim())
        .filter(|tag| !tag.is_empty() && seen.insert(tag.to_lowercase()))
        .map(|tag| serde_json::json!(tag))
        .collect::<Vec<_>>();
    if new.is_empty() {
        return None;
    }
    let mut all = list(known);
    all.extend(new);
    Some(serde_json::Value::Array(all))
}

/// 全都来自同一个网站时说出是哪个。优先看网页：图片自己的地址常常在别的域名上。
pub(in super::super) fn common_site<'i>(
    mut items: impl Iterator<Item = (&'i Metadata, Option<&'i str>)>,
) -> Option<String> {
    let site = |(metadata, address): (&Metadata, Option<&str>)| {
        let page = metadata.get(PAGE_URL).and_then(serde_json::Value::as_str);
        page.and_then(url_host)
            .or_else(|| address.and_then(url_host))
    };
    let first = site(items.next()?)?;
    items
        .all(|item| site(item).as_deref() == Some(first.as_str()))
        .then(|| format!("来自 {first}"))
}

/// 网址里的域名，不带用户名、端口和开头的 `www.`。
fn url_host(url: &str) -> Option<String> {
    let (_, rest) = url.split_once("://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = authority.rsplit('@').next()?.split(':').next()?;
    let host = host.strip_prefix("www.").unwrap_or(host);
    (!host.is_empty()).then(|| host.to_lowercase())
}
