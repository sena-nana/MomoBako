//! 条件树换成「可能命中的素材」。

use super::docs::{DocSet, Reach};
use super::*;
use crate::services::local_zone::day_start;
use crate::services::repository::conditions::{
    field_type, unread_conditions, FieldType, Moment, Test,
};
use crate::services::repository::field_values::{canonical_field, split_field};
use crate::services::repository::search_engine::color_family::CLOSE_COLOR;
use rusqlite::TransactionBehavior;
use std::cell::OnceCell;

/// 时间存成浮点秒数会丢掉最后几位，两头各放宽这么多秒。
const TIME_SLACK: f64 = 0.001;
/// 「最近几天」在索引里查和逐条判断之间，现在这个时刻会往后走一点。
const NOW_SLACK: f64 = 60.0;

/// 可能命中的素材编号，不带代表整个文件夹的那些主文件。`None` 是没法缩小，要看整个库。
///
/// 索引只为了快，它出什么错都不能让搜索失败：记下来，照样整库看。
pub(in super::super) fn candidates(
    connection: &Connection,
    repo: &RepositoryRecord,
    kinds: &Arc<AssetKinds>,
    condition: &Condition,
) -> Option<Vec<String>> {
    if !narrows(condition) {
        return None;
    }
    build::catch_up(connection, &repo.library, kinds)
        .and_then(|()| narrowed(connection, repo, kinds, condition, &|| {}))
        .unwrap_or_else(|error| {
            build::log_failure("lookupFailed", &repo.library, &error);
            None
        })
}

/// 在一个读事务里查完。后台随时会提交一批：查叶子、换成素材编号、读队列要是各看各的，
/// 刚换了编号又出了队列的素材就两头都没有；中途重建还会让编号对到别的素材上。
///
/// `after_leaves` 在查完叶子以后调用，测试用来插进一次提交。
pub(super) fn narrowed(
    connection: &Connection,
    repo: &RepositoryRecord,
    kinds: &AssetKinds,
    condition: &Condition,
    after_leaves: &dyn Fn(),
) -> Result<Option<Vec<String>>, rusqlite::Error> {
    // 延迟事务从第一次读开始定住，下面全部的读都在它里面。外面已有事务就用那一个。
    let _snapshot = connection
        .is_autocommit()
        .then(|| Transaction::new_unchecked(connection, TransactionBehavior::Deferred))
        .transpose()?;
    if !build::is_ready(connection, kinds)? {
        return Ok(None);
    }
    let lookup = Lookup {
        connection,
        repo,
        live: OnceCell::new(),
    };
    let Reach::Docs(docs) = lookup.sides(condition)?.yes else {
        return Ok(None);
    };
    after_leaves();
    let mut ids = lookup.asset_ids(&docs)?;
    // 排着队还没索引到的不知道命不命中，都带上。
    let mut pending = connection.prepare_cached(PENDING_SQL)?;
    let pending = pending
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<Result<HashSet<_>, _>>()?;
    ids.retain(|id| !pending.contains(id));
    ids.extend(pending);
    Ok(Some(ids))
}

/// 列结果清单时，索引分出来的两份。
pub(in super::super) struct Narrowed {
    /// 一定命中的编号。
    pub(super) sure: DocSet,
    /// 要逐条看的素材：拿不准的、排着队没索引到的，和 `aside` 里的。
    pub(in super::super) doubtful: Vec<String>,
    /// 一定没命中的编号，算整个资源库里的缺号时还要看它们的组。
    pub(super) missed: DocSet,
}

/// 把条件分成「一定命中」和「要逐条看」两份。`aside` 是索引里的内容和对外的不一样、总要逐条看的素材。
/// `None` 是索引用不了，或者大半都拿不准，不如整库看。要和后面的读取在同一个读事务里。
///
/// `members` 有时只有这些素材可能命中（看合集），别的都算没命中。
///
/// 算法：条件都认得出时，可能「是」又不可能「不是」的就一定命中（见 [`Sides`]），不用读它的元数据。
pub(in super::super) fn narrow_list<'a>(
    connection: &Connection,
    repo: &RepositoryRecord,
    kinds: &AssetKinds,
    condition: &Condition,
    members: Option<&HashSet<String>>,
    aside: impl Iterator<Item = &'a String>,
) -> Result<Option<Narrowed>, rusqlite::Error> {
    if !build::is_ready(connection, kinds)? {
        return Ok(None);
    }
    let lookup = Lookup {
        connection,
        repo,
        live: OnceCell::new(),
    };
    let sides = lookup.sides(condition)?;
    let live = lookup.live()?;
    // 取值表里留着作废的旧编号，要和有效的取交集。
    let within = |reach| match reach {
        Reach::All => live.clone(),
        Reach::Docs(docs) => docs.intersect(live),
    };
    let mut doc_of =
        connection.prepare_cached("SELECT doc FROM asset_index WHERE asset_id = ?1")?;
    let mut yes = within(sides.yes);
    if let Some(members) = members {
        let mut docs = DocSet::default();
        for asset_id in members {
            if let Some(doc) = doc_of.query_row([asset_id], |row| row.get(0)).optional()? {
                docs.insert(doc);
            }
        }
        yes = yes.intersect(&docs);
    }
    // 有认不出的条件时，不可能「不是」的也可能是「说不准」，一个都断定不了。
    let no = if unread_conditions(condition).is_empty() {
        within(sides.no)
    } else {
        live.clone()
    };
    let mut apart = lookup.docs(
        &format!("SELECT doc FROM asset_index WHERE asset_id IN ({PENDING_SQL})"),
        [],
    )?;
    let mut doubtful = connection
        .prepare_cached(PENDING_SQL)?
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<Result<HashSet<_>, _>>()?;
    for asset_id in aside {
        if let Some(doc) = doc_of.query_row([asset_id], |row| row.get(0)).optional()? {
            apart.insert(doc);
        }
        doubtful.insert(asset_id.clone());
    }
    let unsure = yes.clone().intersect(&no).without(&apart);
    if unsure.len() > live.len() / 2 {
        return Ok(None);
    }
    doubtful.extend(lookup.asset_ids(&unsure)?);
    Ok(Some(Narrowed {
        missed: live.clone().without(&apart).without(&yes),
        sure: yes.without(&no).without(&apart),
        doubtful: doubtful.into_iter().collect(),
    }))
}

/// 条件里有没有东西可查；空条件不用碰索引。
fn narrows(condition: &Condition) -> bool {
    let mut found = false;
    condition.each_field(&mut |leaf| {
        found |= !(leaf.field.trim() == "asset.folder" && leaf.value == "");
    });
    found
}

/// 一个条件的两面：可能「是」的和可能「不是」的。查得准时两边不重叠；认不出的条件两边都没有。
struct Sides {
    yes: Reach,
    no: Reach,
}

impl Sides {
    fn flipped(self) -> Self {
        Self {
            yes: self.no,
            no: self.yes,
        }
    }
}

/// 时间范围的一头，在两种存法里各在哪儿，以及拿不准的有多宽。
struct Edge {
    at: f64,
    slack: f64,
    day: f64,
    day_slack: f64,
}

impl Edge {
    fn open_ended(at: f64) -> Self {
        Self {
            at,
            slack: 0.0,
            day: at,
            day_slack: 0.0,
        }
    }

    /// 一个时刻。只写到日的值算当地那天开始，落在哪边要看时区，前后各留两天。
    fn at(at: f64, slack: f64) -> Self {
        Self {
            at,
            slack,
            day: (at / 86_400.0).floor(),
            day_slack: 2.0,
        }
    }

    /// 只写到日的。`ends` 是 1 时要的是当地这天结束，是 0 时要的是开始。
    fn day(day: i64, ends: i64) -> Self {
        Self {
            at: day_start(day + ends) as f64,
            slack: TIME_SLACK,
            day: day as f64,
            day_slack: 0.0,
        }
    }
}

struct Lookup<'a> {
    connection: &'a Connection,
    repo: &'a RepositoryRecord,
    live: OnceCell<DocSet>,
}

impl Lookup<'_> {
    /// 索引里现在有效的全部编号。
    fn live(&self) -> Result<&DocSet, rusqlite::Error> {
        if let Some(live) = self.live.get() {
            return Ok(live);
        }
        let live = self.docs("SELECT doc FROM asset_index", [])?;
        Ok(self.live.get_or_init(|| live))
    }

    fn docs(&self, sql: &str, params: impl rusqlite::Params) -> Result<DocSet, rusqlite::Error> {
        let mut statement = self.connection.prepare_cached(sql)?;
        let mut rows = statement.query(params)?;
        let mut docs = DocSet::default();
        while let Some(row) = rows.next()? {
            docs.insert(row.get(0)?);
        }
        Ok(docs)
    }

    fn asset_ids(&self, docs: &DocSet) -> Result<Vec<String>, rusqlite::Error> {
        let mut statement = self
            .connection
            .prepare_cached("SELECT doc, asset_id FROM asset_index")?;
        let mut rows = statement.query([])?;
        let mut ids = Vec::with_capacity(docs.len());
        while let Some(row) = rows.next()? {
            if docs.contains(row.get(0)?) {
                ids.push(row.get(1)?);
            }
        }
        Ok(ids)
    }

    /// 整棵树。和 `evaluate` 一样是三种结果：`all` 要每条都可能「是」，有一条可能「不是」就可能「不是」；
    /// `any` 反过来，`none` 是 `any` 换面。
    fn sides(&self, condition: &Condition) -> Result<Sides, rusqlite::Error> {
        let fold = |items: &[Condition], all: bool| -> Result<Sides, rusqlite::Error> {
            let mut sides = Sides {
                yes: Reach::All,
                no: Reach::nothing(),
            };
            for item in items {
                let item = self.sides(item)?;
                let item = if all { item } else { item.flipped() };
                sides.yes = sides.yes.and(item.yes);
                sides.no = sides.no.or(item.no);
            }
            Ok(if all { sides } else { sides.flipped() })
        };
        match condition {
            Condition::All(items) => fold(&items.all, true),
            // 空的一组等于没有条件。
            Condition::Any(items) if items.any.is_empty() => fold(&[], true),
            Condition::Any(items) => fold(&items.any, false),
            Condition::None(items) => fold(&items.none, false).map(Sides::flipped),
            Condition::Field(leaf) => match Test::read(leaf) {
                Some(test) => self.leaf(leaf.field.trim(), &test),
                None => Ok(Sides {
                    yes: Reach::nothing(),
                    no: Reach::nothing(),
                }),
            },
            Condition::Unread(_) => Ok(Sides {
                yes: Reach::nothing(),
                no: Reach::nothing(),
            }),
        }
    }

    fn leaf(&self, field: &str, test: &Test) -> Result<Sides, rusqlite::Error> {
        let kind = field_type(field);
        match test {
            Test::Empty(empty) => {
                let filled = match field {
                    "asset.text" => self.exact(self.live()?.clone())?,
                    "asset.folder" => self.scan_terms("asset.path", &|path| path.contains('/'))?,
                    _ => self.exact(self.present(split_field(field).0)?)?,
                };
                Ok(if *empty { filled.flipped() } else { filled })
            }
            Test::Is(wanted) if kind == Some(FieldType::Number) => {
                let mut yes = DocSet::default();
                for number in wanted.iter().filter_map(|text| text.parse::<f64>().ok()) {
                    yes = yes.union(&self.between(field, number, number)?);
                }
                self.maybe(yes)
            }
            Test::Is(wanted) => self.is_one_of(field, kind, wanted),
            Test::Contains(wanted) if kind == Some(FieldType::Text) => {
                self.scan_terms(field, &|term| wanted.iter().any(|text| term.contains(text)))
            }
            Test::Contains(wanted) => {
                let whole = field == "asset.text";
                if whole
                    && wanted
                        .iter()
                        .any(|text| touches(&self.repo.summary.name, text))
                {
                    return self.unknown();
                }
                let docs = self.text(wanted)?;
                if whole {
                    self.exact(docs)
                } else {
                    // 整段文字里有，不一定就在这个字段里。
                    self.maybe(docs)
                }
            }
            Test::Number { min, max, open } => {
                let low = min.unwrap_or(f64::NEG_INFINITY);
                let high = max.unwrap_or(f64::INFINITY);
                let above = if *open && min.is_some() { ">" } else { ">=" };
                let below = if *open && max.is_some() { "<" } else { "<=" };
                self.exact(self.docs(
                    &format!(
                        "SELECT doc FROM asset_numbers
                         WHERE {FIELD} AND value {above} ?2 AND value {below} ?3"
                    ),
                    params![field, low, high],
                )?)
            }
            Test::Time { min, max, open } => {
                let from = min.map_or(Edge::open_ended(f64::NEG_INFINITY), |min| match min {
                    Moment::At(at) => Edge::at(seconds(at), TIME_SLACK),
                    Moment::Day(day) => Edge::day(day + i64::from(*open), 0),
                });
                let to = max.map_or(Edge::open_ended(f64::INFINITY), |max| match max {
                    Moment::At(at) => Edge::at(seconds(at), TIME_SLACK),
                    Moment::Day(day) => Edge::day(day - i64::from(*open), 1),
                });
                self.times(field, &from, &to)
            }
            Test::WithinDays(days) => {
                let since = seconds(OffsetDateTime::now_utc()) - days * 86400.0;
                self.times(
                    field,
                    &Edge::at(since, NOW_SLACK),
                    &Edge::open_ended(f64::INFINITY),
                )
            }
            Test::Within(folders) => {
                if folders.iter().any(String::is_empty) {
                    return self.exact(self.live()?.clone());
                }
                let mut docs = DocSet::default();
                for folder in folders {
                    docs = docs.union(&self.docs(
                        r#"
                        SELECT i.doc FROM assets a JOIN asset_index i ON i.asset_id = a.asset_id
                        WHERE a.repo_id = ?1 AND (a.path = ?2 OR (a.path > ?3 AND a.path < ?4))
                        "#,
                        // '0' 紧跟在 '/' 后面，两头夹出来的就是这个文件夹里面的。
                        [
                            self.repo.library.as_str(),
                            folder,
                            &format!("{folder}/"),
                            &format!("{folder}0"),
                        ],
                    )?);
                }
                self.exact(docs)
            }
            Test::Color { near, families } => {
                let mut docs = DocSet::default();
                for family in families {
                    docs = docs.union(&self.equal(field, family)?);
                }
                for wanted in near {
                    docs = docs.union(&self.near(field, *wanted)?);
                }
                self.exact(docs)
            }
        }
    }

    /// 查得准：有效的里面不在这些里的就「不是」。
    fn exact(&self, docs: DocSet) -> Result<Sides, rusqlite::Error> {
        let no = self.live()?.clone().without(&docs);
        Ok(Sides {
            yes: Reach::Docs(docs),
            no: Reach::Docs(no),
        })
    }

    /// 只知道不在这些里的一定「不是」。
    fn maybe(&self, docs: DocSet) -> Result<Sides, rusqlite::Error> {
        Ok(Sides {
            yes: Reach::Docs(docs),
            no: Reach::All,
        })
    }

    fn unknown(&self) -> Result<Sides, rusqlite::Error> {
        Ok(Sides {
            yes: Reach::All,
            no: Reach::All,
        })
    }

    /// 一定「是」的和可能「是」的分开给。
    fn bounded(&self, sure: DocSet, possible: DocSet) -> Result<Sides, rusqlite::Error> {
        let no = self.live()?.clone().without(&sure);
        Ok(Sides {
            yes: Reach::Docs(possible.union(&sure)),
            no: Reach::Docs(no),
        })
    }

    fn is_one_of(
        &self,
        field: &str,
        kind: Option<FieldType>,
        wanted: &[String],
    ) -> Result<Sides, rusqlite::Error> {
        let (key, bucket) = split_field(field);
        if kind == Some(FieldType::Open) && bucket.is_some() {
            // 「2026-10」要的一定以同一个年份开头，具体到月由逐条判断。
            let mut docs = DocSet::default();
            for year in wanted.iter().map(|text| text.chars().take(4)) {
                let year = year.collect::<String>();
                docs = docs.union(&self.docs(
                    &format!(
                        "SELECT doc FROM asset_terms WHERE {FIELD} AND term >= ?2 AND term < ?3"
                    ),
                    params![canonical_field(key), year, format!("{year}\u{10ffff}")],
                )?);
            }
            return self.maybe(docs);
        }
        let field = if kind == Some(FieldType::Open) {
            canonical_field(field)
        } else {
            field
        };
        let mut sure = DocSet::default();
        let mut possible = DocSet::default();
        for text in wanted {
            let term = clipped(text);
            let docs = self.equal(field, term)?;
            if is_clipped(term) {
                possible = possible.union(&docs);
            } else {
                sure = sure.union(&docs);
            }
        }
        self.bounded(sure, possible)
    }

    fn equal(&self, field: &str, term: &str) -> Result<DocSet, rusqlite::Error> {
        self.docs(
            &format!("SELECT doc FROM asset_terms WHERE {FIELD} AND term = ?2"),
            [field, term],
        )
    }

    /// 这个字段有值的。
    fn present(&self, field: &str) -> Result<DocSet, rusqlite::Error> {
        let terms = self.docs(
            &format!("SELECT doc FROM asset_terms WHERE {FIELD}"),
            [field],
        )?;
        let numbers = format!("SELECT doc FROM asset_numbers WHERE {FIELD}");
        let mut docs = terms.union(&self.docs(&numbers, [field])?);
        for field in [time_field(field), day_field(field)] {
            docs = docs.union(&self.docs(&numbers, [field])?);
        }
        Ok(docs)
    }

    /// 逐个看这个字段的取值。截短过的看不全，只算可能。
    fn scan_terms(
        &self,
        field: &str,
        test: &dyn Fn(&str) -> bool,
    ) -> Result<Sides, rusqlite::Error> {
        let mut statement = self
            .connection
            .prepare_cached(&format!("SELECT doc, term FROM asset_terms WHERE {FIELD}"))?;
        let mut rows = statement.query([field])?;
        let mut sure = DocSet::default();
        let mut possible = DocSet::default();
        while let Some(row) = rows.next()? {
            let term = row.get_ref(1)?.as_str()?;
            if test(term) {
                sure.insert(row.get(0)?);
            } else if is_clipped(term) {
                possible.insert(row.get(0)?);
            }
        }
        self.bounded(sure, possible)
    }

    /// 合在一起搜的文字里有其中一个的。
    fn text(&self, wanted: &[String]) -> Result<DocSet, rusqlite::Error> {
        let mut statement = self
            .connection
            .prepare_cached("SELECT doc, text FROM asset_text")?;
        let mut rows = statement.query([])?;
        let mut docs = DocSet::default();
        while let Some(row) = rows.next()? {
            let text = row.get_ref(1)?.as_str()?;
            if wanted.iter().any(|wanted| text.contains(wanted)) {
                docs.insert(row.get(0)?);
            }
        }
        Ok(docs)
    }

    fn between(&self, field: &str, low: f64, high: f64) -> Result<DocSet, rusqlite::Error> {
        self.docs(
            &format!("SELECT doc FROM asset_numbers WHERE {FIELD} AND value >= ?2 AND value <= ?3"),
            params![field, low, high],
        )
    }

    /// 带时刻的和只写到日的分开存，各查各的再合起来。
    fn times(&self, field: &str, from: &Edge, to: &Edge) -> Result<Sides, rusqlite::Error> {
        let instants = time_field(field);
        let days = day_field(field);
        let sure = self
            .between(&instants, from.at + from.slack, to.at - to.slack)?
            .union(&self.between(&days, from.day + from.day_slack, to.day - to.day_slack)?);
        let possible = self
            .between(&instants, from.at - from.slack, to.at + to.slack)?
            .union(&self.between(&days, from.day - from.day_slack, to.day + to.day_slack)?);
        self.bounded(sure, possible)
    }

    /// 接近一个颜色的。色值按红在最高位存成数，先按红的一段缩小，再算距离。
    fn near(&self, field: &str, wanted: [i32; 3]) -> Result<DocSet, rusqlite::Error> {
        let red = |value: i32| f64::from(value.clamp(0, 255) << 16);
        let mut statement = self.connection.prepare_cached(&format!(
            "SELECT doc, value FROM asset_numbers WHERE {FIELD} AND value >= ?2 AND value <= ?3"
        ))?;
        let mut rows = statement.query(params![
            field,
            red(wanted[0] - CLOSE_COLOR),
            red(wanted[0] + CLOSE_COLOR) + f64::from(0xffff)
        ])?;
        let mut docs = DocSet::default();
        while let Some(row) = rows.next()? {
            let packed = row.get::<_, f64>(1)? as i32;
            let color = [packed >> 16, packed >> 8 & 0xff, packed & 0xff];
            if close_color(color, wanted) {
                docs.insert(row.get(0)?);
            }
        }
        Ok(docs)
    }
}

/// 字段名换成索引里的编号；没有这个字段时什么也查不到。
const FIELD: &str = "field = (SELECT field FROM asset_index_fields WHERE name = ?1)";

/// 资源库的名字也算在能搜的文字里，但索引里没有存。要找的词有可能碰到它时，不能用索引。
fn touches(repo_name: &str, wanted: &str) -> bool {
    let name = format!("{} ", repo_name.to_lowercase());
    name.contains(wanted)
        || wanted
            .match_indices(' ')
            .any(|(at, _)| name.ends_with(&wanted[..=at]))
}
