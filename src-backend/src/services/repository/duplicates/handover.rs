//! 多的那几份有的东西接到留下的那份上：标签、评分、说明、来历、手动合成的组、用户填过的别的字段，合集、播放集、快捷入口、进度和封面。
//!
//! 留下的那份自己有的都不盖掉。改的每一行都先报给操作记录，整件能撤。

use super::records::{COVER, PLAYLIST_ITEM, PROGRESS, SHORTCUT};
use super::*;
use crate::services::repository::collections::{
    add_members, ensure_collection, rank_in_motion, touch_leaving, Container, PLACEMENT,
};
use crate::services::repository::operation::{entry_name, unique_suffix, RecordKind, Row, Touched};
use serde_json::{json, Value};

mod filled;

pub(super) use filled::{filled_by_user, Filled};

type Metadata = BTreeMap<String, Value>;

const TAGS: &str = "tagGroups";
const RATING: &str = "rating";
const COMMENT: &str = "comment";
/// `comment` 空着时读的是它。
const NOTE: &str = "note";
const LINK: &str = "link";

/// 一组里的一份。
#[derive(Debug, Clone)]
pub(super) struct Copy {
    pub(super) asset_id: String,
    pub(super) path: String,
}

/// 除了标签和元数据以外，事务以前就看好的。
#[derive(Default)]
pub(super) struct Extras {
    /// 复制到留下的那份名下的封面。
    pub(super) cover: Option<String>,
    /// 硬链接的那几份所在的文件夹，换成同名合集。
    pub(super) folders: Vec<String>,
}

/// 接过去。写的都在 `tx` 里，除了 `keep` 的元数据都报给了 `touched`。
pub(super) fn hand_over(
    tx: &Transaction<'_>,
    touched: &mut Touched<'_>,
    keep: &Copy,
    drops: &[Copy],
    extras: &Extras,
) -> Result<(), String> {
    let library = touched.site().library();
    let theirs = drops
        .iter()
        .map(|copy| filled(tx, copy))
        .collect::<Result<Vec<_>, _>>()
        .map_err(db_error)?;
    let mine = filled(tx, keep).map_err(db_error)?;
    // 接过来的是程序写的标签：并过、改过名的用现在的名字。
    let renames = tags::pointers(tx, library).map_err(db_error)?;
    revision::patch_in_transaction(
        tx,
        library,
        &keep.asset_id,
        "duplicates.merge",
        None,
        |now, _| {
            let others: Vec<_> = theirs.iter().map(|other| other.values.clone()).collect();
            let mut patch = filled_by_user(&mine, &theirs);
            patch.extend(merged_metadata(now, &others));
            renames.metadata(&mut patch);
            patch
        },
    )?;
    for copy in drops {
        take_collections(tx, touched, &keep.asset_id, &copy.asset_id)?;
        take_playlists(tx, touched, &keep.asset_id, &copy.asset_id)?;
        take_shortcuts(tx, touched, keep, copy)?;
        take_progress(tx, touched, &keep.asset_id, &copy.asset_id)?;
    }
    for folder in &extras.folders {
        stand_in_for_folder(tx, touched, folder, &keep.asset_id)?;
    }
    if let Some(cover) = &extras.cover {
        let row = Row::from([("thumbnailPath".to_string(), json!(cover))]);
        change(tx, touched, &COVER, &keep.asset_id, Some(row))?;
    }
    Ok(())
}

/// 一份的元数据和各是谁填的，没有写标签字段的用索引里的标签补上。
fn filled(tx: &Transaction<'_>, copy: &Copy) -> Result<Filled, rusqlite::Error> {
    let mut values = load_metadata_map_from_transaction(tx, &copy.asset_id)?;
    if !values.contains_key(TAGS) {
        values.insert(TAGS.to_string(), json!(load_tags(tx, &copy.asset_id)?));
    }
    Ok(Filled {
        values,
        origins: load_origins(tx, &copy.asset_id)?,
        filename: entry_name(&copy.path).to_string(),
    })
}

fn is_blank(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => true,
        Some(Value::String(text)) => text.trim().is_empty(),
        Some(_) => false,
    }
}

/// 留下的那份要补上什么。标签都并过来，评分取最高的，别的只填空着的；网址只有一格放得下一个，多出来的排进 `moreSourceUrls`。
pub(super) fn merged_metadata(mine: &Metadata, theirs: &[Metadata]) -> Metadata {
    let mut now = mine.clone();
    let mut patch = Metadata::new();
    let mut add = |now: &mut Metadata, more: Metadata| {
        now.extend(more.clone());
        patch.extend(more);
    };
    let stars = |metadata: &Metadata| metadata.get(RATING).and_then(Value::as_f64);
    let best = theirs.iter().filter(|other| stars(other).is_some());
    let best = best.max_by(|one, two| stars(one).partial_cmp(&stars(two)).expect("都是数"));
    let rated = best.and_then(|other| other.get(RATING));
    for other in theirs {
        let mut incoming = Metadata::new();
        for key in [
            LINK,
            gather::SOURCE_URL,
            gather::PAGE_URL,
            TAGS,
            MANUAL_GROUP_KEY,
        ] {
            if let Some(value) = other.get(key).filter(|value| !is_blank(Some(value))) {
                incoming.insert(key.to_string(), value.clone());
            }
        }
        if let Some(rating) = rated {
            incoming.insert(RATING.to_string(), rating.clone());
        }
        let comment = [COMMENT, NOTE]
            .into_iter()
            .filter_map(|key| other.get(key))
            .find(|value| !is_blank(Some(value)));
        if let Some(comment) = comment.filter(|_| is_blank(now.get(NOTE))) {
            incoming.insert(COMMENT.to_string(), comment.clone());
        }
        let more = gather::add_to_existing(&now, &incoming, &[]);
        add(&mut now, more);
        let more = further_addresses(&now, other);
        add(&mut now, more);
    }
    patch
}

/// 对方记着、这边哪里都没有的网址，排在 `moreSourceUrls` 后面。
fn further_addresses(now: &Metadata, other: &Metadata) -> Metadata {
    let listed = |metadata: &Metadata| match metadata.get(gather::MORE_SOURCE_URLS) {
        Some(Value::Array(urls)) => urls.clone(),
        _ => Vec::new(),
    };
    let addresses = |metadata: &Metadata| {
        [LINK, gather::SOURCE_URL, gather::PAGE_URL]
            .into_iter()
            .filter_map(|key| metadata.get(key).cloned())
            .chain(listed(metadata))
            .collect::<Vec<_>>()
    };
    let mut known = addresses(now);
    let mut urls = listed(now);
    let had = urls.len();
    for address in addresses(other) {
        if !is_blank(Some(&address)) && !known.contains(&address) {
            known.push(address.clone());
            urls.push(address);
        }
    }
    match urls.len() == had {
        true => Metadata::new(),
        false => Metadata::from([(gather::MORE_SOURCE_URLS.to_string(), urls.into())]),
    }
}

/// 把一行改成 `wanted`，空的是去掉。
fn change(
    tx: &Transaction<'_>,
    touched: &mut Touched<'_>,
    kind: &'static RecordKind,
    id: &str,
    wanted: Option<Row>,
) -> Result<(), String> {
    touched.touch(tx, kind, id)?;
    let now = (kind.read)(touched.site(), tx, id)?;
    if now == wanted {
        return Ok(());
    }
    (kind.write)(touched.site(), tx, id, now.as_ref(), wanted.as_ref())
}

/// 两份都在同一处时留下哪一行：排在前面的，没排过次序的算最后。
fn earlier(mine: Option<Row>, theirs: Row, order: &str) -> Row {
    let Some(mine) = mine else {
        return theirs;
    };
    let later = |row: &Row| (row.get(order).is_none(), row.get(order).cloned());
    let ((mine_last, mine_at), (their_last, their_at)) = (later(&mine), later(&theirs));
    let theirs_first = match (&mine_at, &their_at) {
        (Some(Value::String(mine)), Some(Value::String(theirs))) => theirs < mine,
        (Some(mine), Some(theirs)) => theirs.as_i64() < mine.as_i64(),
        _ => mine_last && !their_last,
    };
    if theirs_first {
        theirs
    } else {
        mine
    }
}

fn ids(tx: &Transaction<'_>, sql: &str, asset_id: &str) -> Result<Vec<String>, String> {
    tx.prepare_cached(sql)
        .and_then(|mut statement| {
            statement
                .query_map([asset_id], |row| row.get(0))?
                .collect::<Result<Vec<_>, _>>()
        })
        .map_err(db_error)
}

/// 在哪几个合集里都换成留下的那份。文件夹里的手动次序跟着文件走，不接。
fn take_collections(
    tx: &Transaction<'_>,
    touched: &mut Touched<'_>,
    keep: &str,
    copy: &str,
) -> Result<(), String> {
    let sql = "SELECT container_id FROM placements
               WHERE asset_id = ?1 AND container_kind = 'collection' ORDER BY container_id";
    for collection in ids(tx, sql, copy)? {
        let (theirs, mine) = (
            format!("collection/{collection}/{copy}"),
            format!("collection/{collection}/{keep}"),
        );
        let Some(row) = (PLACEMENT.read)(touched.site(), tx, &theirs)? else {
            continue;
        };
        let known = (PLACEMENT.read)(touched.site(), tx, &mine)?;
        let container = Container::collection(&collection);
        touch_leaving(tx, touched, &container, &[copy])?;
        change(tx, touched, &PLACEMENT, &theirs, None)?;
        let row = match rank_in_motion(touched.site().library(), tx, &container)? {
            // 这里正重新排着，原来那份的位置说不准，留下的那份当新来的接在最后。
            Some(_) if known.is_none() => {
                add_members(
                    touched.site().library(),
                    tx,
                    touched,
                    &container,
                    &[keep.to_string()],
                )?;
                continue;
            }
            Some(_) => continue,
            None => earlier(known, row, "rank"),
        };
        change(tx, touched, &PLACEMENT, &mine, Some(row))?;
    }
    Ok(())
}

fn take_playlists(
    tx: &Transaction<'_>,
    touched: &mut Touched<'_>,
    keep: &str,
    copy: &str,
) -> Result<(), String> {
    let sql = "SELECT playlist_id || '/' || playlist_item_id FROM playlist_items
               WHERE asset_id = ?1 ORDER BY playlist_id";
    let mine = ids(tx, sql, keep)?;
    for theirs in ids(tx, sql, copy)? {
        let playlist = theirs.split('/').next().unwrap_or_default();
        let known = mine
            .iter()
            .find(|id| id.split('/').next() == Some(playlist))
            .cloned();
        let id =
            known.unwrap_or_else(|| format!("{playlist}/{}", playlist_item_id_for(playlist, keep)));
        let Some(row) = (PLAYLIST_ITEM.read)(touched.site(), tx, &theirs)? else {
            continue;
        };
        let known = (PLAYLIST_ITEM.read)(touched.site(), tx, &id)?;
        // 一个播放集里一件素材只有一项，先让开再写。
        change(tx, touched, &PLAYLIST_ITEM, &theirs, None)?;
        let mut row = earlier(known, row, "sortOrder");
        row.insert("assetId".to_string(), json!(keep));
        change(tx, touched, &PLAYLIST_ITEM, &id, Some(row))?;
    }
    Ok(())
}

/// 指着它的快捷入口改指留下的那份；已经有指着那份的，留排在前面的位置，多的一个去掉。
fn take_shortcuts(
    tx: &Transaction<'_>,
    touched: &mut Touched<'_>,
    keep: &Copy,
    copy: &Copy,
) -> Result<(), String> {
    let pointing = |copy: &Copy| {
        tx.prepare_cached(
            "SELECT shortcut_id FROM repository_shortcuts
             WHERE repo_id = ?1 AND target_kind = 'file' AND target_path = ?2
             ORDER BY sort_order, shortcut_id",
        )
        .and_then(|mut statement| {
            statement
                .query_map(params![touched.site().library(), copy.path], |row| {
                    row.get::<_, String>(0)
                })?
                .collect::<Result<Vec<_>, _>>()
        })
        .map_err(db_error)
    };
    let (theirs, mut mine) = (pointing(copy)?, pointing(keep)?.into_iter().next());
    for id in theirs {
        let Some(mut row) = (SHORTCUT.read)(touched.site(), tx, &id)? else {
            continue;
        };
        let Some(known) = &mine else {
            row.insert("targetPath".to_string(), json!(keep.path));
            change(tx, touched, &SHORTCUT, &id, Some(row))?;
            mine = Some(id);
            continue;
        };
        let Some(mut kept) = (SHORTCUT.read)(touched.site(), tx, known)? else {
            continue;
        };
        change(tx, touched, &SHORTCUT, &id, None)?;
        let first = earlier(Some(kept.clone()), row, "sortOrder");
        if let Some(order) = first.get("sortOrder") {
            kept.insert("sortOrder".to_string(), order.clone());
        }
        change(tx, touched, &SHORTCUT, known, Some(kept))?;
    }
    Ok(())
}

/// 最近打开的是另一份时，接着它的进度。
fn take_progress(
    tx: &Transaction<'_>,
    touched: &mut Touched<'_>,
    keep: &str,
    copy: &str,
) -> Result<(), String> {
    let Some(theirs) = (PROGRESS.read)(touched.site(), tx, copy)? else {
        return Ok(());
    };
    let mine = (PROGRESS.read)(touched.site(), tx, keep)?;
    let opened = |row: &Row| {
        let at = row.get("lastOpenedAt").and_then(Value::as_str);
        at.and_then(parse_rfc3339_timestamp)
    };
    if mine.is_some_and(|mine| opened(&mine) >= opened(&theirs)) {
        return Ok(());
    }
    change(tx, touched, &PROGRESS, keep, Some(theirs))
}

/// 硬链接的那份原来在 `folder` 里：找到或新建同名的合集，连上面几层一起，把留下的那份放进去。
fn stand_in_for_folder(
    tx: &Transaction<'_>,
    touched: &mut Touched<'_>,
    folder: &str,
    keep: &str,
) -> Result<(), String> {
    let mut parent: Option<String> = None;
    for name in folder.split('/').filter(|name| !name.is_empty()) {
        let known = tx
            .query_row(
                "SELECT collection_id FROM collections
                 WHERE repo_id = ?1 AND parent_id IS ?2 AND name = ?3
                 ORDER BY sort_order, created_at LIMIT 1",
                params![touched.site().library(), parent, name],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(db_error)?;
        if let Some(known) = known {
            parent = Some(known);
            continue;
        }
        let id = format!("collection-{}", unique_suffix(name));
        let wanted = Collection {
            collection_id: id.clone(),
            parent_id: parent.take(),
            name: name.to_string(),
            ..Collection::default()
        };
        ensure_collection(tx, touched, wanted)?;
        parent = Some(id);
    }
    let Some(collection) = parent else {
        return Ok(());
    };
    let library = touched.site().library();
    let container = Container::collection(&collection);
    add_members(library, tx, touched, &container, &[keep.to_string()])?;
    Ok(())
}
