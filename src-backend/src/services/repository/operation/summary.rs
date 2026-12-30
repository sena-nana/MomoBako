//! 「最近做过的事」，以及 Ctrl+Z、Ctrl+Y 接下来会动哪一件。
//!
//! 一件事可能有十万项，打开列表不能把它们都读出来：几项、几项没退回由数据库数，缩略图只取头几项；
//! 东西还在不在回收站里要一个个看磁盘，只看头一批。

use super::*;

/// 列表最多给这么多件。
const LISTED: i64 = 300;
/// 一行最多几张缩略图。
const SAMPLES: usize = 3;
/// 一件事最多去回收站里看这么多项。
const PROBED: usize = 200;

/// 现在还算做着的。
const STANDING: &str = "state IN ('done', 'undoing')";
/// 放进了回收站的，和 [`Place::Trash`] 存的写法对应。
const IN_TRASH: &str = "instr(after_json, '{\"trash\"') = 1";

/// 「最近做过的事」，新的在前。全部撤销了的不在里面。
pub(in super::super) fn list_operations(
    state: &RepositoryState,
    repo_id: &str,
) -> Result<Vec<OperationSummary>, String> {
    let (repo, connection) = open_repository(state, repo_id)?;
    let site = Site::new(&state.root, &repo)?;
    find_headers(
        &connection,
        "repo_id = ?1 AND (state = 'done' OR (kind = 'organize' AND state != 'undone'))
         ORDER BY sequence DESC LIMIT ?2",
        &[&repo.library, &LISTED],
    )
    .map_err(db_error)?
    .iter()
    .map(|header| summarize(state, &site, &connection, header))
    .collect()
}

/// Ctrl+Z、Ctrl+Y 接下来会动哪一件，不动手。界面按它决定要不要先放开正在用的文件。
pub(in super::super) fn peek_operation(
    state: &RepositoryState,
    repo_id: &str,
    action: OperationAction,
) -> Result<Option<OperationSummary>, String> {
    let (repo, connection) = open_repository(state, repo_id)?;
    let Some(header) = undo::next_in_line(&connection, &repo.library, &state.session_id, action)
        .map_err(db_error)?
    else {
        return Ok(None);
    };
    let site = Site::new(&state.root, &repo)?;
    summarize(state, &site, &connection, &header).map(Some)
}

/// 一件事数出来的几个数。
struct Tally {
    /// 动过几项，没做成的不算。撤的时候拆开的文件夹还是一项，和那句话里说的一样。
    total: usize,
    standing: usize,
    /// 其中放进了回收站的。
    trashed: usize,
    /// 其中写着没退成的原因的。
    failed: usize,
}

/// 查一件事的各项时用的两个条件。
struct Shown {
    /// 能退的：路上建的文件夹和借临时名字让位的那一步不算。
    all: String,
    /// 其中数成几项、画成缩略图的，和 [`counted`] 一样：有文件和元数据就不数跟着改的记录。
    main: String,
}

fn shown_items(connection: &Connection, operation_id: &str) -> Result<Shown, String> {
    let has = |condition: &str| {
        connection
            .prepare_cached(&format!(
                "SELECT EXISTS (
                   SELECT 1 FROM operation_items WHERE operation_id = ?1 AND {condition}
                 )"
            ))
            .and_then(|mut statement| {
                statement.query_row([operation_id], |row| row.get::<_, bool>(0))
            })
            .map_err(db_error)
    };
    if !has("what != 'emptyFolder'")? {
        let all = "TRUE".to_string();
        return Ok(Shown {
            main: all.clone(),
            all,
        });
    }
    let all = format!(
        "what != 'emptyFolder' AND instr(COALESCE(after_json, ''), '{}') = 0",
        arrange::TEMPORARY_PREFIX
    );
    let main = if has("what NOT IN ('emptyFolder', 'record')")? {
        format!("{all} AND what != 'record'")
    } else if has(records::PLACEMENTS)? {
        records::PLACEMENTS.to_string()
    } else {
        all.clone()
    };
    Ok(Shown { all, main })
}

/// 不是从文件夹里拆出来的；拆出来的和那个文件夹都存着它是第几项，见 `contents`。
const WHOLE: &str = "(contents_json IS NULL OR what = 'folder')";

fn tally(
    connection: &Connection,
    operation_id: &str,
    Shown { all, main }: &Shown,
) -> Result<Tally, String> {
    connection
        .query_row(
            &format!(
                "SELECT COUNT(*) FILTER (
                          WHERE state NOT IN ('failed', 'skipped') AND {main} AND {WHOLE}
                        ) + COUNT(DISTINCT contents_json) FILTER (WHERE NOT {WHOLE}),
                        COUNT(*) FILTER (WHERE {STANDING} AND {all}),
                        COUNT(*) FILTER (WHERE {STANDING} AND {all} AND {IN_TRASH}),
                        COUNT(*) FILTER (WHERE {STANDING} AND {all} AND error IS NOT NULL)
                 FROM operation_items WHERE operation_id = ?1"
            ),
            [operation_id],
            |row| {
                let count = |index| row.get::<_, u32>(index).map(|count| count as usize);
                Ok(Tally {
                    total: count(0)?,
                    standing: count(1)?,
                    trashed: count(2)?,
                    failed: count(3)?,
                })
            },
        )
        .map_err(db_error)
}

/// 在回收站里却拿不回来的：各是什么原因、几项。
struct Lost {
    reasons: Vec<(String, usize)>,
    /// 其中在各组里的，组号 → 几项。
    groups: HashMap<i64, usize>,
    /// 是不是每一项都看过。
    complete: bool,
}

/// 用和撤销时一样的核对去看。先看头一批；都没了而回收站也是空的，剩下的不用看也没了。
fn find_lost(
    site: &Site<'_>,
    connection: &Connection,
    operation_id: &str,
    shown: &str,
    trashed: usize,
) -> Result<Lost, String> {
    let mut reasons = Vec::<(String, usize)>::new();
    let mut groups = HashMap::new();
    let mut probed = 0;
    if trashed > 0 {
        let condition = format!("{shown} AND {STANDING} AND {IN_TRASH}");
        visit_items(connection, operation_id, &condition, |item| {
            let place = item.after.as_ref().ok_or("操作记录里少了位置")?;
            if let Err(reason) = site.check_unchanged(connection, &item, place) {
                if let Some(group) = item.group {
                    *groups.entry(group).or_default() += 1;
                }
                match reasons.iter_mut().find(|(known, _)| *known == reason) {
                    Some((_, count)) => *count += 1,
                    None => reasons.push((reason, 1)),
                }
            }
            probed += 1;
            Ok(probed < PROBED)
        })?;
    }
    let mut complete = probed >= trashed;
    if let (false, [(reason, count)]) = (complete, &mut reasons[..]) {
        let emptied = || {
            fs::read_dir(repository_trash_dir(&site.root))
                .is_ok_and(|mut rest| rest.next().is_none())
        };
        if reason == GONE_FOR_GOOD && *count == probed && emptied() {
            *count = trashed;
            complete = true;
        }
    }
    Ok(Lost {
        reasons,
        groups,
        complete,
    })
}

/// 文件一个都回不来的组里，跟着改的元数据和记录有几项：它们也退不了，见 `group`。
fn count_stranded(
    connection: &Connection,
    operation_id: &str,
    lost: &Lost,
    trashed: usize,
) -> Result<usize, String> {
    if lost.groups.is_empty() || !lost.complete {
        return Ok(0);
    }
    let all = lost.reasons.iter().map(|(_, count)| count).sum::<usize>() == trashed;
    let mut stranded = 0;
    let mut statement = connection
        .prepare_cached(&format!(
            "SELECT group_number, COUNT(*) FILTER (WHERE {IN_TRASH}),
                    COUNT(*) FILTER (WHERE what IN ('metadata', 'record'))
             FROM operation_items
             WHERE operation_id = ?1 AND {STANDING} AND group_number IS NOT NULL
             GROUP BY group_number"
        ))
        .map_err(db_error)?;
    let mut rows = statement.query([operation_id]).map_err(db_error)?;
    while let Some(row) = rows.next().map_err(db_error)? {
        let count = |index| row.get::<_, u32>(index).map(|count| count as usize);
        let group = row.get::<_, i64>(0).map_err(db_error)?;
        let (away, values) = (count(1).map_err(db_error)?, count(2).map_err(db_error)?);
        if away > 0 && (all || lost.groups.get(&group) == Some(&away)) {
            stranded += values;
        }
    }
    Ok(stranded)
}

/// 没退成的几项：头一个的原因和一共几项。`known` 是上面已经说过的原因。
fn first_failure(
    connection: &Connection,
    operation_id: &str,
    shown: &str,
    known: &[(String, usize)],
) -> Result<Option<(String, usize)>, String> {
    let failures = connection
        .prepare_cached(&format!(
            "SELECT error, COUNT(*) FROM operation_items
             WHERE operation_id = ?1 AND {shown} AND {STANDING} AND error IS NOT NULL
             GROUP BY error ORDER BY MIN(position)"
        ))
        .and_then(|mut statement| {
            statement
                .query_map([operation_id], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, u32>(1)? as usize))
                })?
                .collect::<Result<Vec<_>, _>>()
        })
        .map_err(db_error)?;
    let mut failures = failures
        .into_iter()
        .filter(|(error, _)| !known.iter().any(|(reason, _)| reason == error));
    Ok(failures.next().map(|(error, count)| {
        (
            error,
            count + failures.map(|(_, count)| count).sum::<usize>(),
        )
    }))
}

pub(super) fn summarize(
    state: &RepositoryState,
    site: &Site<'_>,
    connection: &Connection,
    header: &Header,
) -> Result<OperationSummary, String> {
    let operation_id = &header.operation_id;
    let shown = shown_items(connection, operation_id)?;
    let tally = tally(connection, operation_id, &shown)?;
    let lost = find_lost(site, connection, operation_id, &shown.all, tally.trashed)?;
    let stranded = count_stranded(connection, operation_id, &lost, tally.trashed)?;
    let mut notes = Vec::from_iter(header.note.clone());
    for (reason, count) in &lost.reasons {
        notes.push(match lost.complete {
            true if *count + stranded == tally.standing => reason.clone(),
            true => format!("其中 {count} 项{reason}"),
            false => format!("其中至少 {count} 项{reason}"),
        });
    }
    if tally.failed > 0 {
        let failure = first_failure(connection, operation_id, &shown.all, &lost.reasons)?;
        if let Some((error, count)) = failure {
            notes.push(format!("{count} 项没有退回：{error}"));
        }
    }
    let lost = lost.reasons.iter().map(|(_, count)| count).sum::<usize>();
    let mut samples = Vec::<OperationSample>::new();
    visit_items(connection, operation_id, &shown.main, |item| {
        let (path, is_folder) = match self::shown(site, connection, &item)? {
            Named::Entry { path, is_folder } => (path, is_folder),
            Named::Other(_) => return Ok(true),
        };
        if !path.is_empty() && samples.iter().all(|sample| sample.path != path) {
            samples.push(OperationSample {
                path,
                is_folder,
                thumbnail_path: None,
            });
        }
        Ok(samples.len() < SAMPLES)
    })?;
    attach_thumbnails(state, site, connection, &mut samples)?;
    Ok(OperationSummary {
        repo_id: site.repo.summary.repo_id.clone(),
        operation_id: operation_id.clone(),
        kind: header.kind,
        actor: header.actor.clone(),
        own: header.actor == Origin::UI
            && header.session_id.as_deref() == Some(state.session_id.as_str()),
        summary: header.summary.clone(),
        note: (!notes.is_empty()).then(|| notes.join("，")),
        state: header.state,
        can_undo: tally.standing > lost + stranded
            || matches!(
                header.state,
                OperationState::Running | OperationState::Undoing
            ),
        total: tally.total,
        samples,
        created_at: header.created_at.clone(),
    })
}

/// 一项给人看的样子。
pub(in super::super) enum Named {
    /// 资源库里的一个文件或文件夹。
    Entry { path: String, is_folder: bool },
    /// 合集、标签这些不在磁盘上的，给它的名字。
    Other(String),
}

impl Named {
    pub(super) fn into_text(self) -> String {
        match self {
            Self::Entry { path, .. } => path,
            Self::Other(name) => name,
        }
    }

    /// 一个素材现在的位置，已经没有了的是空的。
    pub(in super::super) fn asset(connection: &Connection, asset_id: &str) -> Result<Self, String> {
        let record = place::asset_record(connection, asset_id)?;
        Ok(Self::Entry {
            path: record.map(|(path, _)| path).unwrap_or_default(),
            is_folder: false,
        })
    }
}

/// 一项怎么给人看：文件在哪，素材现在在哪，或者是哪个合集、哪个标签。
pub(super) fn shown(
    site: &Site<'_>,
    connection: &Connection,
    item: &Item,
) -> Result<Named, String> {
    match item.what {
        What::Metadata => Named::asset(connection, &item.target),
        What::Record => records::named(site, connection, item),
        _ => Ok(Named::Entry {
            path: item.shown_path().to_string(),
            is_folder: matches!(item.what, What::Folder | What::EmptyFolder),
        }),
    }
}

/// 素材自己的缩略图，有自定义封面的用封面。
fn attach_thumbnails(
    state: &RepositoryState,
    site: &Site<'_>,
    connection: &Connection,
    samples: &mut [OperationSample],
) -> Result<(), String> {
    let entries = samples
        .iter()
        .map(|sample| {
            let kind = if sample.is_folder {
                "directory"
            } else {
                "file"
            };
            (sample.path.clone(), kind.to_string())
        })
        .collect::<Vec<_>>();
    let covers = normalize_entry_thumbnail_map(
        connection,
        &site.repo,
        &state.repository_thumbnail_root(&site.repo)?,
        load_entry_thumbnail_map_for_paths(connection, site.library(), &entries)
            .map_err(db_error)?,
    )?;
    for (sample, entry) in samples.iter_mut().zip(&entries) {
        sample.thumbnail_path = match covers.get(entry) {
            Some(cover) => Some(cover.path.clone()),
            None => connection
                .query_row(
                    "SELECT thumbnail_path FROM assets WHERE repo_id = ?1 AND path = ?2",
                    params![site.library(), sample.path],
                    |row| row.get::<_, Option<String>>(0),
                )
                .optional()
                .map_err(db_error)?
                .flatten(),
        };
    }
    Ok(())
}
