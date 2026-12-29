//! 看着像的分组：拿后台看过的图分组，内容一样的只算一张。

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::{LazyLock, PoisonError};

use super::analysis::{self, Looked};
use super::dismissed::Dismissed;
use super::fingerprint::Fingerprint;
use super::merge::managed_by;
use super::near::group_similar;
use super::picture::{describe, Described};
use super::same::collected_order;
use super::*;

/// 拍摄时间。
const SHOT_AT: &str = "shotAt";
/// 长宽比差这么多以内算一样：缩小时边长要取整。
const SAME_RATIO: f64 = 0.01;

/// 一次分好的组，每组是素材编号，第一个最大。
type Groups = Arc<Vec<Vec<String>>>;

/// 分好的组先留着，要比的东西一点没变就不重新分。十万张分一次要几秒。每个库的每一档只留最近一次。
static GROUPED: LazyLock<Mutex<HashMap<(PathBuf, Closeness), (u64, Groups)>>> =
    LazyLock::new(Mutex::default);

impl RepositoryState {
    /// 看着像的有哪几组。还有没看过的就在后台接着看，先交回看过的里面有的。
    pub fn list_similar(&self, request: SimilarRequest) -> Result<SimilarPictures, String> {
        self.ensure_initialized()?;
        let repo = self.load_repository_record(&request.repo_id)?;
        let connection = self.open_repository_connection(&repo)?;
        let (looked, total) = analysis::load(&connection, &repo).map_err(db_error)?;
        let pending = total - looked.len();
        if pending > 0 {
            analysis::start(&connection, &repo, true);
        }
        let found = groups(&repo, &connection, looked, request.closeness)?;
        let ids: Vec<_> = found.iter().flatten().cloned().collect();
        let mut described = describe(self, &repo, &connection, &ids)?;
        let mut groups = Vec::with_capacity(found.len());
        for ids in found.iter() {
            let members: Vec<_> = ids.iter().filter_map(|id| described.remove(id)).collect();
            if members.len() < 2 {
                continue;
            }
            groups.push(SimilarGroup {
                key: members[0].picture.asset_id.clone(),
                facts: facts(&members),
                members: members.into_iter().map(|member| member.picture).collect(),
            });
        }
        Ok(SimilarPictures {
            groups,
            pending,
            total,
            managed_by: managed_by(&repo),
        })
    }

    /// 同步完以后在后台看新来的、换过内容的图。
    pub(crate) fn look_at_pictures(&self, repo_id: &str) -> Result<(), String> {
        let repo = self.load_repository_record(repo_id)?;
        let connection = self.open_repository_connection(&repo)?;
        analysis::start(&connection, &repo, false);
        Ok(())
    }
}

/// 很像的有几组，按看过的算，和还有几张没看过。一张都还没看过时没有组数。
pub(super) fn count(
    repo: &RepositoryRecord,
    connection: &Connection,
) -> Result<(Option<usize>, usize), String> {
    let (looked, total) = analysis::load(connection, repo).map_err(db_error)?;
    let pending = total - looked.len();
    if looked.is_empty() && pending > 0 {
        return Ok((None, pending));
    }
    let groups = groups(repo, connection, looked, Closeness::Very)?;
    Ok((Some(groups.len()), pending))
}

/// 要拿来比的一张。
struct Candidate {
    asset_id: String,
    content_key: String,
    size_bytes: i64,
    pixels: i64,
    fingerprint: Fingerprint,
}

fn groups(
    repo: &RepositoryRecord,
    connection: &Connection,
    looked: Vec<Looked>,
    closeness: Closeness,
) -> Result<Groups, String> {
    let candidates = candidates(connection, &repo.library, looked)?;
    let dismissed = Dismissed::load(connection, &repo.library, DuplicateKind::Similar)?;
    let mut hasher = DefaultHasher::new();
    for candidate in &candidates {
        (&candidate.asset_id, &candidate.content_key).hash(&mut hasher);
    }
    dismissed.mark(&mut hasher);
    let combined = combined(connection, &repo.library).map_err(db_error)?;
    combined.hash(&mut hasher);
    let mark = hasher.finish();
    let place = (PathBuf::from(&repo.summary.path), closeness);
    let kept = || GROUPED.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((then, groups)) = kept().get(&place) {
        if *then == mark {
            return Ok(groups.clone());
        }
    }
    let (names, prints): (Vec<_>, Vec<_>) = candidates
        .into_iter()
        .map(|picture| ((picture.asset_id, picture.content_key), picture.fingerprint))
        .unzip();
    let settled = |group: &[usize]| {
        let members: Vec<_> = group
            .iter()
            .map(|at| (names[*at].0.as_str(), names[*at].1.as_str()))
            .collect();
        let together = combined.get(members[0].0);
        let together = together.filter(|id| {
            let mut others = members.iter();
            others.all(|(member, _)| combined.get(*member) == Some(*id))
        });
        together.is_some() || dismissed.settles(&members)
    };
    let found = group_similar(&prints, closeness, settled, || false).unwrap_or_default();
    let named = |group: Vec<usize>| group.into_iter().map(|at| names[at].0.clone()).collect();
    let groups: Groups = Arc::new(found.into_iter().map(named).collect());
    kept().insert(place, (mark, groups.clone()));
    Ok(groups)
}

/// 用户合成了组的素材各在哪一组。已经合在一组的看着像，不用再问。
fn combined(
    connection: &Connection,
    repo_id: &LibraryKey,
) -> Result<BTreeMap<String, String>, rusqlite::Error> {
    connection
        .prepare(
            "SELECT metadata.asset_id, json_extract(metadata.value_json, '$.id') FROM metadata
             JOIN assets ON assets.asset_id = metadata.asset_id
             WHERE metadata.key = ?1 AND assets.repo_id = ?2
               AND json_type(metadata.value_json, '$.id') = 'text'",
        )?
        .query_map(params![MANUAL_GROUP_KEY, repo_id], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?
        .collect()
}

/// 有得比的图，大的在前。内容一样的只留一张，和一样的那边留的是同一份。
fn candidates(
    connection: &Connection,
    repo_id: &LibraryKey,
    looked: Vec<Looked>,
) -> Result<Vec<Candidate>, String> {
    let mut order = HashMap::new();
    let mut seen = HashSet::new();
    let repeated: HashSet<_> = looked
        .iter()
        .filter(|picture| !seen.insert(&picture.content_key))
        .map(|picture| picture.content_key.clone())
        .collect();
    if !repeated.is_empty() {
        let ids: Vec<_> = looked
            .iter()
            .filter(|picture| repeated.contains(&picture.content_key))
            .map(|picture| picture.asset_id.clone())
            .collect();
        order = collected(connection, &ids).map_err(db_error)?;
    }
    let mut first = HashMap::<String, String>::new();
    for picture in looked
        .iter()
        .filter(|picture| repeated.contains(&picture.content_key))
    {
        let known = first
            .entry(picture.content_key.clone())
            .or_insert_with(|| picture.asset_id.clone());
        if order.get(&picture.asset_id) < order.get(known) {
            known.clone_from(&picture.asset_id);
        }
    }
    let pixels = pixels(connection, repo_id).map_err(db_error)?;
    let mut candidates: Vec<_> = looked
        .into_iter()
        .filter(|picture| {
            first
                .get(&picture.content_key)
                .is_none_or(|first| *first == picture.asset_id)
        })
        .filter_map(|picture| {
            Some(Candidate {
                pixels: pixels.get(&picture.asset_id).copied().unwrap_or_default(),
                fingerprint: picture.fingerprint?,
                asset_id: picture.asset_id,
                content_key: picture.content_key,
                size_bytes: picture.size_bytes,
            })
        })
        .collect();
    candidates.sort_by(|one, two| {
        (two.pixels, two.size_bytes)
            .cmp(&(one.pixels, one.size_bytes))
            .then_with(|| one.asset_id.cmp(&two.asset_id))
    });
    Ok(candidates)
}

/// 这些素材谁先收进来，见 [`collected_order`]。
#[allow(clippy::type_complexity)]
fn collected(
    connection: &Connection,
    asset_ids: &[String],
) -> Result<HashMap<String, (bool, Option<OffsetDateTime>, usize, String)>, rusqlite::Error> {
    connection
        .prepare(
            "SELECT a.asset_id, a.path, COALESCE(json_extract(added.value_json, '$'), a.created_at)
             FROM assets a
             LEFT JOIN metadata added ON added.asset_id = a.asset_id AND added.key = 'addedToLibraryAt'
             WHERE a.asset_id IN (SELECT value FROM json_each(?1))",
        )?
        .query_map([serde_json::json!(asset_ids).to_string()], |row| {
            let (path, added) = (row.get::<_, String>(1)?, row.get::<_, String>(2)?);
            Ok((row.get(0)?, collected_order(&added, &path)))
        })?
        .collect()
}

/// 读得出宽高的图各有多少像素。
fn pixels(
    connection: &Connection,
    repo_id: &LibraryKey,
) -> Result<HashMap<String, i64>, rusqlite::Error> {
    connection
        .prepare(
            "SELECT wide.asset_id, CAST(json_extract(wide.value_json, '$') AS REAL)
                                 * CAST(json_extract(high.value_json, '$') AS REAL)
             FROM metadata wide
             JOIN metadata high ON high.asset_id = wide.asset_id AND high.key = 'height'
             JOIN assets ON assets.asset_id = wide.asset_id
             WHERE wide.key = 'width' AND assets.repo_id = ?1",
        )?
        .query_map([repo_id], |row| {
            let pixels = row.get::<_, Option<f64>>(1)?.unwrap_or_default();
            Ok((row.get(0)?, pixels as i64))
        })?
        .collect()
}

/// 一组里的异同。有一张读不出的就不说。
fn facts(members: &[Described]) -> SimilarFacts {
    let same = |one: &str, two: &str| {
        let plain = |extension: &str| match extension.to_ascii_lowercase().as_str() {
            "jpeg" | "jpe" | "jfif" => "jpg".to_string(),
            "tiff" => "tif".to_string(),
            other => other.to_string(),
        };
        plain(one) == plain(two)
    };
    let first = &members[0].picture;
    let sizes = members
        .iter()
        .map(|member| member.picture.width.zip(member.picture.height))
        .collect::<Option<Vec<_>>>();
    let shots = members
        .iter()
        .map(|member| parse_rfc3339_timestamp(member.metadata.get(SHOT_AT)?.as_str()?))
        .collect::<Option<Vec<_>>>();
    let ratio = |(width, height): &(f64, f64)| width / height;
    let apart = |shots: Vec<OffsetDateTime>| {
        let (first, last) = (shots.iter().min()?, shots.iter().max()?);
        Some((*last - *first).whole_seconds())
    };
    SimilarFacts {
        same_pixels: sizes
            .as_ref()
            .map(|sizes| sizes.iter().all(|size| *size == sizes[0])),
        same_ratio: sizes.as_ref().map(|sizes| {
            let first = ratio(&sizes[0]);
            sizes
                .iter()
                .all(|size| (ratio(size) - first).abs() <= first * SAME_RATIO)
        }),
        same_format: members
            .iter()
            .all(|member| same(&member.picture.extension, &first.extension)),
        seconds_apart: shots.and_then(apart),
    }
}
