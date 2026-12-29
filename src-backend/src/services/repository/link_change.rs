//! 批量改来源网址：把网址里的一段换掉、写成一个网址，或者去掉。改之前能先看会改成什么样。
//!
//! 换哪一段看用户怎么写（[`Part`]）：`http(s)://` 开头的换网址的开头，像域名的换主机名，别的照文字换。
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
            let part = Part::of(from);
            let replaced = |value: &serde_json::Value| {
                let next = value.as_str().and_then(|text| part.replaced(text, to));
                next.map(|next| web_address(&next)).transpose()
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

/// 要换掉的那一段。
enum Part<'f> {
    /// 网址的开头，断在路径分界上才算：`https://a.test/x` 不动 `https://a.test/xyz`。
    Prefix(&'f str),
    /// 整个主机名（可以带端口），和后面跟着的一段路径。子域名写了才算：`a.test` 不动 `www.a.test`。
    Host {
        host: &'f str,
        path: &'f str,
    },
    Text(&'f str),
}

impl<'f> Part<'f> {
    fn of(from: &'f str) -> Self {
        if scheme_end(from).is_some() {
            return Self::Prefix(from);
        }
        let (host, path) = from.split_at(from.find('/').unwrap_or(from.len()));
        match is_host(host) {
            true => Self::Host { host, path },
            false => Self::Text(from),
        }
    }

    /// 换好的网址，里面没有这一段时是空的。协议和主机名不分大小写，路径分。
    ///
    /// 换的是主机名或者网址的开头时，接上剩下的路径要正好一个斜杠（[`join`]）；照文字换的不补也不去。
    fn replaced(&self, address: &str, to: &str) -> Option<String> {
        match self {
            Self::Text(from) => address.contains(from).then(|| address.replace(from, to)),
            Self::Prefix(from) => {
                let (head, path) = split_origin(from);
                let (known, rest) = split_origin(address);
                if !same(head, known) {
                    return None;
                }
                after_path(rest, path).map(|rest| join(to, rest, path))
            }
            Self::Host { host, path } => {
                let (origin, rest) = split_origin(address);
                let rest = after_path(rest, path)?;
                let start = scheme_end(origin)?;
                let start = origin.rfind('@').map_or(start, |at| at + 1);
                let (known, port) = split_port(&origin[start..]);
                let (wanted, wanted_port) = split_port(host);
                if !same(known, wanted) || !(wanted_port.is_empty() || wanted_port == port) {
                    return None;
                }
                if scheme_end(to).is_some() {
                    return Some(join(to, rest, path));
                }
                // 没有写端口的，原来的端口留着，跟在新的主机名后面。
                let port = if wanted_port.is_empty() { port } else { "" };
                let (new, folder) = to.split_at(to.find('/').unwrap_or(to.len()));
                let head = &origin[..start];
                let place = join(&format!("{new}{port}{folder}"), rest, path);
                Some(format!("{head}{place}"))
            }
        }
    }
}

fn same(left: &str, right: &str) -> bool {
    left.to_lowercase() == right.to_lowercase()
}

/// `http://`、`https://` 有多长；不是这样开头的没有。
fn scheme_end(address: &str) -> Option<usize> {
    let mut schemes = ["http://", "https://"].iter();
    let found = schemes.find(|scheme| {
        let head = address.get(..scheme.len());
        head.is_some_and(|head| head.eq_ignore_ascii_case(scheme))
    });
    found.map(|scheme| scheme.len())
}

/// 协议和主机名那一头，与后面的路径。
fn split_origin(address: &str) -> (&str, &str) {
    let start = scheme_end(address).unwrap_or(0);
    let end = address[start..].find(['/', '?', '#']);
    address.split_at(end.map_or(address.len(), |end| start + end))
}

fn split_port(host: &str) -> (&str, &str) {
    let port = host.rfind(':').filter(|at| {
        let port = &host[at + 1..];
        !port.is_empty() && port.chars().all(|letter| letter.is_ascii_digit())
    });
    host.split_at(port.unwrap_or(host.len()))
}

/// 网址里断得开的地方。
const EDGES: [char; 4] = ['/', '?', '#', '&'];

/// `rest` 以 `path` 开头、又断在分界上时，后面剩下的。
fn after_path<'r>(rest: &'r str, path: &str) -> Option<&'r str> {
    let left = rest.strip_prefix(path)?;
    let whole = path.is_empty() || path.ends_with(EDGES) || path.ends_with('=');
    (whole || left.is_empty() || left.starts_with(EDGES)).then_some(left)
}

/// 新的开头接上剩下的 `rest`：两边都有斜杠时去掉一个，都断不开时补一个，免得剩下的粘进主机名或前一段路径里。
/// `path` 是换掉的那段里主机名后面的部分，断在 `=` 后面的是换参数，新的开头带着路径时原样接上。
fn join(head: &str, rest: &str, path: &str) -> String {
    let value = path.ends_with('=') && !split_origin(head).1.is_empty();
    if rest.is_empty() || value {
        return format!("{head}{rest}");
    }
    let apart = head.ends_with(EDGES) || head.ends_with('=') || rest.starts_with(EDGES);
    match rest.strip_prefix('/').filter(|_| head.ends_with('/')) {
        Some(rest) => format!("{head}{rest}"),
        None if apart => format!("{head}{rest}"),
        None => format!("{head}/{rest}"),
    }
}

/// 像不像域名：至少两段，每段是字母、数字和短横，最后一段不全是数字。
fn is_host(text: &str) -> bool {
    let (host, _) = split_port(text);
    let plain = |label: &str| {
        !label.is_empty()
            && label
                .chars()
                .all(|letter| letter.is_alphanumeric() || letter == '-')
    };
    let last = host.rsplit('.').next().unwrap_or_default();
    host.contains('.')
        && host.split('.').all(plain)
        && last.chars().any(|letter| !letter.is_ascii_digit())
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
    let mut more = 0;
    if let Ok(patch) = &changed {
        // 列表里的一个个数。
        let single = SINGLE.iter().filter(|key| patch.contains_key(**key));
        let next = patch.get(MORE_SOURCE_URLS).map(|_| more_addresses(patch));
        let known = more_addresses(current).iter().enumerate();
        let listed = known
            .filter(|(index, known)| next.is_some_and(|next| next.get(*index) != Some(*known)));
        more = (single.count() + listed.count()).saturating_sub(1);
    }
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
        more,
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
    // 解析时会跳过多出来的斜杠，把路径当成主机名。
    let hosted = scheme_end(text).is_some_and(|start| !text[start..].starts_with('/'));
    let valid = hosted && reqwest::Url::parse(text).is_ok_and(|url| url.has_host());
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

    /// 换域名只换整个主机名，换网址只换断在路径分界上的开头；别的照文字换。
    #[test]
    fn hosts_and_prefixes_are_replaced_whole() {
        for (from, to, address, expected) in [
            ("a.test", "b.test", "https://data.test/a.test", None),
            ("a.test", "b.test", "https://www.a.test/1", None),
            ("a.test", "b.test", "https://a.test.cn/1", None),
            (
                "A.test",
                "b.test",
                "HTTPS://a.TEST/1",
                Some("HTTPS://b.test/1"),
            ),
            (
                "www.a.test",
                "b.test",
                "https://www.a.test/1",
                Some("https://b.test/1"),
            ),
            (
                "a.test",
                "b.test/works",
                "https://me@a.test:8080/1",
                Some("https://me@b.test:8080/works/1"),
            ),
            (
                "a.test:8080",
                "b.test",
                "https://a.test:8080/1",
                Some("https://b.test/1"),
            ),
            ("a.test:8080", "b.test", "https://a.test/1", None),
            (
                "a.test/old",
                "b.test/new",
                "https://a.test/old/1",
                Some("https://b.test/new/1"),
            ),
            ("a.test/old", "b.test/new", "https://a.test/older/1", None),
            (
                "a.test",
                "https://b.test",
                "http://a.test/1",
                Some("https://b.test/1"),
            ),
            (
                "http://a.test",
                "https://a.test",
                "http://a.test/1",
                Some("https://a.test/1"),
            ),
            (
                "http://a.test",
                "https://a.test",
                "http://a.test.cn/1",
                None,
            ),
            (
                "http://a.test",
                "https://a.test",
                "https://b.test/?u=http://a.test/1",
                None,
            ),
            (
                "https://A.test/x",
                "https://b.test",
                "https://a.test/x?p=1",
                Some("https://b.test?p=1"),
            ),
            (
                "https://a.test/x",
                "https://b.test",
                "https://a.test/X",
                None,
            ),
            (
                "https://a.test/x/",
                "https://b.test/",
                "https://a.test/x/1",
                Some("https://b.test/1"),
            ),
            (
                "/works/",
                "/w/",
                "https://a.test/works/1",
                Some("https://a.test/w/1"),
            ),
            (
                "https://old.test/",
                "https://new.test",
                "https://old.test/works/1",
                Some("https://new.test/works/1"),
            ),
            (
                "https://old.test/",
                "https://new.test",
                "https://old.test/?p=1",
                Some("https://new.test?p=1"),
            ),
            (
                "old.test/",
                "new.test",
                "https://old.test/1",
                Some("https://new.test/1"),
            ),
            (
                "old.test/",
                "https://new.test",
                "https://old.test/1",
                Some("https://new.test/1"),
            ),
            (
                "https://old.test",
                "https://new.test/",
                "https://old.test/works/1",
                Some("https://new.test/works/1"),
            ),
            (
                "old.test",
                "new.test/",
                "https://old.test:80/works/1",
                Some("https://new.test:80/works/1"),
            ),
            (
                "https://old.test/?id=",
                "https://new.test/p-",
                "https://old.test/?id=5",
                Some("https://new.test/p-5"),
            ),
            (
                "https://old.test/?id=",
                "https://new.test",
                "https://old.test/?id=5",
                Some("https://new.test/5"),
            ),
            (
                "/works/",
                "/w",
                "https://a.test/works/1",
                Some("https://a.test/w1"),
            ),
            (
                "id=1",
                "id=2",
                "https://a.test/?id=1",
                Some("https://a.test/?id=2"),
            ),
        ] {
            let current = metadata(serde_json::json!({ "link": address }));
            let patch = patch(&replace(from, to), &current).unwrap();
            let got = patch.get("link").and_then(serde_json::Value::as_str);
            assert_eq!(got, expected, "{from} -> {to}: {address}");
        }
    }

    #[test]
    fn a_result_that_is_no_web_address_changes_nothing() {
        let current = metadata(serde_json::json!({
            "link": "https://a.test/1", "sourceUrl": "https://b.test/1"
        }));
        assert!(patch(&replace("https://a.test", "ftp://a.test"), &current).is_err());
        // 主机名换成空的，后面的路径不能顶上去当主机名。
        assert!(patch(&replace("a.test", ""), &current).is_err());
        assert!(patch(&replace("a.test/", ""), &current).is_err());
        for address in ["", "a.test", "javascript:alert(1)", "http://"] {
            assert!(check(&set(address, true)).is_err(), "{address}");
        }
        assert!(check(&replace("", "x")).is_err());
    }

    /// 看结果时说得出还改了几个，不动的不算。
    #[test]
    fn a_sample_says_how_many_more_addresses_change() {
        let current = metadata(serde_json::json!({
            "link": "https://a.test/1", "sourceUrl": "https://b.test/1",
            "moreSourceUrls": ["https://a.test/2", "https://b.test/2", "https://a.test/3"]
        }));
        let more = |change: &LinkChange| sample("a".into(), &current, patch(change, &current)).more;
        assert_eq!(more(&replace("a.test", "c.test")), 2);
        assert_eq!(more(&replace("b.test", "c.test")), 1);
        assert_eq!(more(&replace("none.test", "c.test")), 0);
        assert_eq!(more(&LinkChange::Clear), 4);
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
