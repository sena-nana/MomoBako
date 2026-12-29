//! 目录列表的排序：把请求里的 `sort` 收成固定的字段和方向，再排目录条目。
//!
//! 排序在分页以前做，同一个目录各页才接得上。普通目录和回收站的条目类型不同，共用同一套比较规则。

use std::borrow::Cow;
use std::cmp::{Ordering, Reverse};

use super::*;
use crate::services::repository::asset_group::natural_cmp;
use crate::services::repository::collections::{self, Container};
use crate::services::repository::conditions::{field_type, FieldType};
use crate::services::repository::progress::{
    is_progress_key, load_stored_progress, overlay_progress, related_metadata_keys, PROGRESS_KEYS,
    RESTARTED,
};

mod places;
mod ranks;

use places::Places;
use ranks::Ranks;

/// 一次按编号查多少件。
const ID_BATCH: usize = 500;

/// 不超过这么多件时，排序用的值按编号读，比翻整个库的那一项快。
const FEW: usize = if cfg!(test) { 3 } else { 2_000 };

/// 收集时间在元数据里的键。
const COLLECTED_AT: &str = "addedToLibraryAt";

/// 能排的字段。
#[derive(Clone, Debug, Eq, PartialEq)]
enum SortField {
    Name,
    Path,
    /// 每次查询换一个种子，同一次里次序固定。
    Random(u64),
    /// 用户在一个合集或文件夹里手动排的，不分升降。
    Manual,
    ModifiedAt,
    SizeBytes,
    Extension,
    /// 元数据里的一个键，请求里写成 `metadata.<键>`。
    Metadata(String),
}

/// 校验过的目录排序。
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct DirectorySort {
    field: SortField,
    descending: bool,
}

impl DirectorySort {
    /// 解析请求里的排序。字段或方向不认识时报错，不悄悄换成默认顺序。
    pub(super) fn parse(sort: &SearchSort) -> Result<Self, String> {
        let field = match sort.field.trim() {
            "name" | "asset.name" => SortField::Name,
            "path" | "asset.path" => SortField::Path,
            "modifiedAt" | "asset.modifiedAt" => SortField::ModifiedAt,
            "sizeBytes" | "asset.sizeBytes" => SortField::SizeBytes,
            "extension" | "asset.extension" => SortField::Extension,
            "asset.addedAt" => SortField::Metadata(COLLECTED_AT.to_string()),
            "rating" => SortField::Metadata("rating".to_string()),
            "random" => SortField::Random(
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_or(0, |now| now.as_nanos() as u64),
            ),
            collections::MANUAL_SORT => SortField::Manual,
            other => match metadata_sort_field_key(other) {
                Some(key) => SortField::Metadata(key.to_string()),
                None => return Err(format!("unsupported file browser sort field: {other}")),
            },
        };
        let descending = match sort.direction.trim() {
            "asc" => false,
            "desc" => true,
            other => return Err(format!("unsupported file browser sort direction: {other}")),
        };
        Ok(Self { field, descending })
    }

    /// 跟着播放和阅读进度变的字段。
    fn follows_progress(&self) -> bool {
        matches!(&self.field, SortField::Metadata(key) if is_progress_key(key))
    }

    /// 按元数据排时先把这些素材（`None` 是整个资源库）这个键的值读出来，手动排的读 `container` 里的次序；
    /// 按别的字段排不读库。
    pub(super) fn load_values(
        &self,
        connection: &Connection,
        repo_id: &LibraryKey,
        only: Option<&[String]>,
        container: Option<&Container<'_>>,
    ) -> Result<MetadataValues, String> {
        match &self.field {
            SortField::Metadata(key) => {
                MetadataValues::load(connection, repo_id, key, only).map_err(db_error)
            }
            SortField::Manual => {
                let places = Places::load(connection, repo_id, container)?;
                let collected = MetadataValues::load(connection, repo_id, COLLECTED_AT, only);
                Ok(MetadataValues::placed(places, collected.map_err(db_error)?))
            }
            _ => Ok(MetadataValues::default()),
        }
    }
}

/// 依次比较的几个排序，连同要用的元数据值。
pub(in super::super) struct DirectorySorts(Vec<(DirectorySort, MetadataValues)>);

impl DirectorySorts {
    pub(in super::super) fn load(
        connection: &Connection,
        repo_id: &LibraryKey,
        sorts: &[SearchSort],
    ) -> Result<Self, String> {
        Self::load_among(connection, repo_id, sorts, None)
    }

    /// 只读这些素材（`None` 是整个库）的值。
    pub(in super::super) fn load_among(
        connection: &Connection,
        repo_id: &LibraryKey,
        sorts: &[SearchSort],
        only: Option<&[String]>,
    ) -> Result<Self, String> {
        let load = |key: &str| MetadataValues::load_by_asset(connection, repo_id, key, only);
        Self::parse(sorts, load, || Places::load(connection, repo_id, None))
    }

    /// 只给这些条目排序用：自己就带着值的不读库，不多时按编号读。`seed` 是上一次随机排用的种子，
    /// `container` 是手动次序在哪个合集或文件夹里排的。
    pub(in super::super) fn load_for<T: SortableEntry>(
        connection: &Connection,
        repo_id: &LibraryKey,
        sorts: &[SearchSort],
        items: &[T],
        seed: Option<u64>,
        container: Option<&Container<'_>>,
    ) -> Result<Self, String> {
        let load = |key: &str| {
            if items.iter().all(|item| item.stored(key).is_some()) {
                return Ok(MetadataValues::default());
            }
            let indexed = is_plain(key) && field_type(key) == Some(FieldType::Open);
            if items.len() > FEW && indexed {
                if let Some(ranks) = Ranks::load(connection, repo_id, key, items)? {
                    return Ok(MetadataValues {
                        ranks: Some(ranks),
                        ..MetadataValues::default()
                    });
                }
            }
            let few = (items.len() <= FEW).then(|| {
                let ids = items.iter().filter_map(|item| item.asset_id());
                ids.map(str::to_string).collect::<Vec<_>>()
            });
            MetadataValues::load_by_asset(connection, repo_id, key, few.as_deref())
        };
        let places = || Places::load(connection, repo_id, container);
        let mut sorts = Self::parse(sorts, load, places)?;
        if let Some(seed) = seed {
            for (sort, _) in &mut sorts.0 {
                if let SortField::Random(own) = &mut sort.field {
                    *own = seed;
                }
            }
        }
        Ok(sorts)
    }

    fn parse(
        sorts: &[SearchSort],
        load: impl Fn(&str) -> Result<MetadataValues, rusqlite::Error>,
        places: impl Fn() -> Result<Places, String>,
    ) -> Result<Self, String> {
        sorts
            .iter()
            .map(|sort| {
                let sort = DirectorySort::parse(sort)?;
                let values = match &sort.field {
                    SortField::Metadata(key) => load(key).map_err(db_error)?,
                    SortField::Manual => {
                        let places = places()?;
                        MetadataValues::placed(places, load(COLLECTED_AT).map_err(db_error)?)
                    }
                    _ => MetadataValues::default(),
                };
                Ok((sort, values))
            })
            .collect::<Result<_, String>>()
            .map(Self)
    }

    /// 随机排用的种子，没有随机排时没有。
    pub(in super::super) fn seed(&self) -> Option<u64> {
        self.0.iter().find_map(|(sort, _)| match sort.field {
            SortField::Random(seed) => Some(seed),
            _ => None,
        })
    }

    pub(in super::super) fn follow_progress(&self) -> bool {
        self.0.iter().any(|(sort, _)| sort.follows_progress())
    }

    /// 已经按路径排好的条目该怎么重排：第几位放原来的第几个。分不出先后的还是路径的次序，和 [`sort_selected`] 结果一样。
    ///
    /// 只给次序，不搬动条目：十万行来回搬比算键还慢。
    pub(in super::super) fn order<T: SortableEntry>(&self, items: &[T]) -> Vec<usize> {
        let mut order = (0..items.len()).collect::<Vec<_>>();
        match &self.0[..] {
            [] => {}
            [(sort, values)] => {
                let keys = items
                    .iter()
                    .enumerate()
                    .map(|(at, item)| Some((FieldKey::of(item, sort, values).packed()?, at)));
                if let Some(mut keys) = keys.collect::<Option<Vec<_>>>() {
                    // 十万行时整数比逐个字段比快得多。
                    keys.sort_unstable();
                    return keys.into_iter().map(|(_, at)| at).collect();
                }
                order.sort_by_cached_key(|at| FieldKey::of(&items[*at], sort, values));
            }
            sorts => order.sort_by_cached_key(|at| {
                let keys = sorts.iter();
                keys.map(|(sort, values)| FieldKey::of(&items[*at], sort, values))
                    .collect::<Vec<_>>()
            }),
        }
        order
    }
}

/// 按几个字段依次比较；都分不出先后时按路径。
pub(in super::super) fn sort_selected(items: &mut [Selected], sorts: &DirectorySorts) {
    items.sort_by_cached_key(|item| RowKey {
        directory: Reverse(false),
        fields: sorts
            .0
            .iter()
            .map(|(sort, values)| FieldKey::of(item, sort, values))
            .collect(),
        name: NameKey::new(item.path()),
        path: item.path().to_string(),
    });
}

/// 一行的比较键，每行只算一次：文件夹在前，再依次比各字段、名字、路径。
#[derive(Eq, Ord, PartialEq, PartialOrd)]
struct RowKey<'a> {
    directory: Reverse<bool>,
    fields: Vec<FieldKey<'a>>,
    name: NameKey,
    path: String,
}

/// 一行在一个排序字段上的值，没有值的不论方向都排在最后。
#[derive(Eq, PartialEq)]
struct FieldKey<'a> {
    value: Option<FieldValue<'a>>,
    descending: bool,
}

#[derive(Eq, Ord, PartialEq, PartialOrd)]
enum FieldValue<'a> {
    Name(NameKey),
    Text(String),
    /// 从 1970 年起的纳秒数。
    Time(i64),
    Size(i64),
    Shuffled(u64),
    Metadata(Cow<'a, MetadataValue>),
    /// 这个值在各行里的名次，见 [`ranks`]。
    Ranked(u64),
    /// 手动排的名次。
    Placed(u64),
    /// 没有手动排过，收集的时间。
    Unplaced(i64),
}

impl<'a> FieldKey<'a> {
    fn of<T: SortableEntry>(entry: &T, sort: &DirectorySort, values: &'a MetadataValues) -> Self {
        let value = match &sort.field {
            SortField::Metadata(_) if values.ranks.is_some() => {
                let ranks = values.ranks.as_ref();
                ranks
                    .and_then(|ranks| ranks.of(entry))
                    .map(FieldValue::Ranked)
            }
            SortField::Name => Some(FieldValue::Name(NameKey::new(entry.name()))),
            SortField::Path => Some(FieldValue::Name(NameKey::new(entry.path()))),
            SortField::Random(seed) => Some(FieldValue::Shuffled(shuffled(*seed, entry.path()))),
            SortField::Manual => Some(match values.places.of(entry) {
                Some(place) => FieldValue::Placed(place),
                None => {
                    let collected = match values.of(entry, COLLECTED_AT).as_deref() {
                        Some(MetadataValue::Time(time)) => Some(*time),
                        _ => entry.modified_ns(),
                    };
                    FieldValue::Unplaced(collected.unwrap_or(i64::MAX))
                }
            }),
            SortField::ModifiedAt => entry.modified_ns().map(FieldValue::Time),
            SortField::SizeBytes => entry.size_bytes().map(FieldValue::Size),
            SortField::Extension => entry.extension().map(folded).map(FieldValue::Text),
            SortField::Metadata(key) => values.of(entry, key).map(FieldValue::Metadata),
        };
        Self {
            value,
            descending: sort.descending
                && !matches!(sort.field, SortField::Random(_) | SortField::Manual),
        }
    }
}

impl FieldKey<'_> {
    /// 数字、时间和大小压成整数，次序和 [`Ord`] 的一样；文字压不了。
    fn packed(&self) -> Option<(u8, u64)> {
        const SIGN: u64 = 1 << 63;
        let integer = |value: i64| value as u64 ^ SIGN;
        let (rank, bits) = match &self.value {
            None => return Some((u8::MAX, 0)),
            Some(FieldValue::Time(value) | FieldValue::Size(value)) => (0, integer(*value)),
            Some(
                FieldValue::Shuffled(value) | FieldValue::Ranked(value) | FieldValue::Placed(value),
            ) => (0, *value),
            Some(FieldValue::Unplaced(collected)) => (1, integer(*collected)),
            Some(FieldValue::Metadata(value)) => match value.as_ref() {
                // 和 `total_cmp` 一样：负数各位取反，正数只翻符号位。
                MetadataValue::Number(value) => {
                    let bits = value.to_bits();
                    let flipped = if bits & SIGN == 0 { bits ^ SIGN } else { !bits };
                    (0, flipped)
                }
                MetadataValue::Time(value) => (1, integer(*value)),
                MetadataValue::Text(_) => return None,
            },
            Some(FieldValue::Name(_) | FieldValue::Text(_)) => return None,
        };
        Some(if self.descending {
            (1 - rank, !bits)
        } else {
            (rank, bits)
        })
    }
}

impl PartialOrd for FieldKey<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for FieldKey<'_> {
    fn cmp(&self, other: &Self) -> Ordering {
        directed(self.value.as_ref(), other.value.as_ref(), self.descending)
    }
}

/// 元数据值的比较键。不同类型混在一个键里时，数字在前、时间其次、文字最后，次序始终一致。
#[derive(Clone, Debug, PartialEq)]
pub(in super::super) enum MetadataValue {
    Number(f64),
    /// 从 1970 年起的纳秒数。
    Time(i64),
    Text(String),
}

impl MetadataValue {
    /// 空文字、空数组和 `null` 算没有值。写成文字的数字按数字比。
    pub(in super::super) fn of(value: &serde_json::Value) -> Option<Self> {
        if let Some(number) = json_value_to_f64(value) {
            return Some(Self::Number(number));
        }
        if let Some(time) = json_value_to_timestamp(value) {
            return Some(Self::Time(nanoseconds(time)));
        }
        let text = match value {
            serde_json::Value::Null => String::new(),
            serde_json::Value::Array(items) => items
                .iter()
                .map(json_value_to_search_text)
                .collect::<Vec<_>>()
                .join("、"),
            other => json_value_to_search_text(other),
        };
        let text = folded(text.trim());
        (!text.is_empty()).then_some(Self::Text(text))
    }

    fn rank(&self) -> u8 {
        match self {
            Self::Number(_) => 0,
            Self::Time(_) => 1,
            Self::Text(_) => 2,
        }
    }
}

impl Eq for MetadataValue {}

impl PartialOrd for MetadataValue {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for MetadataValue {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Number(left), Self::Number(right)) => left.total_cmp(right),
            (Self::Time(left), Self::Time(right)) => left.cmp(right),
            (Self::Text(left), Self::Text(right)) => left.cmp(right),
            _ => self.rank().cmp(&other.rank()),
        }
    }
}

/// 资源库里一个元数据键的值。普通目录的条目按路径找，回收站的条目按素材 id 找。
#[derive(Debug, Default)]
pub(super) struct MetadataValues {
    by_path: BTreeMap<String, MetadataValue>,
    by_asset: HashMap<String, MetadataValue>,
    /// 有它时只看它。
    ranks: Option<Ranks>,
    /// 手动排的名次。
    places: Places,
}

/// 和别的键、和进度都没关系，元数据表里一行就是一个值。
fn is_plain(key: &str) -> bool {
    related_metadata_keys(key).is_empty() && !PROGRESS_KEYS.contains(&key)
}

impl MetadataValues {
    /// 手动次序要的：排过的看名次，没排过的看收集时间。
    fn placed(places: Places, collected: Self) -> Self {
        Self {
            places,
            ..collected
        }
    }

    /// 一个条目这个键的值。
    fn of<T: SortableEntry>(&self, entry: &T, key: &str) -> Option<Cow<'_, MetadataValue>> {
        match (entry.stored(key), entry.asset_id()) {
            (Some(stored), _) => stored.map(Cow::Owned),
            (None, Some(asset_id)) => self.by_asset.get(asset_id).map(Cow::Borrowed),
            (None, None) => self.by_path.get(entry.path()).map(Cow::Borrowed),
        }
    }

    /// 只按素材编号找时用。和别的键、和进度都没关系的键一行就是一个值，不用对着素材表凑路径，整库读快一半多。
    fn load_by_asset(
        connection: &Connection,
        repo_id: &LibraryKey,
        key: &str,
        only: Option<&[String]>,
    ) -> Result<Self, rusqlite::Error> {
        if only.is_some() || !is_plain(key) {
            return Self::load(connection, repo_id, key, only);
        }
        let mut values = Self::default();
        let mut statement = connection
            .prepare_cached("SELECT asset_id, value_json FROM metadata WHERE key = ?1")?;
        let mut rows = statement.query([key])?;
        while let Some(row) = rows.next()? {
            let value = parse_json_column(row.get_ref(1)?.as_str()?)?;
            if let Some(value) = MetadataValue::of(&value) {
                values.by_asset.insert(row.get(0)?, value);
            }
        }
        Ok(values)
    }

    /// 读出每个素材这个键的值，算法和列表里显示的一样：备注顶评论、叠上进度。
    fn load(
        connection: &Connection,
        repo_id: &LibraryKey,
        key: &str,
        only: Option<&[String]>,
    ) -> Result<Self, rusqlite::Error> {
        let related = related_metadata_keys(key);
        let mut assets = HashMap::<String, (String, BTreeMap<String, serde_json::Value>)>::new();
        let batches: Vec<&[String]> = match only {
            Some(only) => only.chunks(ID_BATCH).collect(),
            None => vec![&[]],
        };
        for batch in batches {
            let marks = |count| vec!["?"; count].join(", ");
            let keys = marks(related.len() + 1);
            let among = match batch.len() {
                0 => String::new(),
                count => format!("AND metadata.asset_id IN ({})", marks(count)),
            };
            let mut statement = connection.prepare_cached(&format!(
                r#"
                SELECT assets.path, assets.asset_id, metadata.key, metadata.value_json
                FROM metadata
                JOIN assets ON assets.asset_id = metadata.asset_id
                WHERE assets.repo_id = ? AND metadata.key IN ({keys}) {among}
                "#
            ))?;
            let wanted = [repo_id.as_str(), key]
                .into_iter()
                .chain(related.iter().copied());
            let wanted = wanted.chain(batch.iter().map(String::as_str));
            let mut rows = statement.query(rusqlite::params_from_iter(wanted))?;
            while let Some(row) = rows.next()? {
                let value = parse_json_column(&row.get::<_, String>(3)?)?;
                assets
                    .entry(row.get(1)?)
                    .or_insert((row.get(0)?, BTreeMap::new()))
                    .1
                    .insert(row.get(2)?, value);
            }
        }
        let progress = load_stored_progress(connection, repo_id, only)?;
        let mut values = Self::default();
        if key == "lastOpenedAt" || key == "progressPercent" {
            values.load_progress(connection, repo_id, key, only)?;
        }
        for (asset_id, (path, mut metadata)) in assets {
            normalize_loaded_metadata(&mut metadata);
            if let Some(progress) = progress.get(&asset_id) {
                overlay_progress(&mut metadata, progress);
            }
            if let Some(value) = metadata.get(key).and_then(MetadataValue::of) {
                values.by_path.insert(path, value.clone());
                values.by_asset.insert(asset_id, value);
            }
        }
        Ok(values)
    }
}

impl MetadataValues {
    /// 进度不在元数据表里，按它排序时从进度表取。
    fn load_progress(
        &mut self,
        connection: &Connection,
        repo_id: &LibraryKey,
        key: &str,
        only: Option<&[String]>,
    ) -> Result<(), rusqlite::Error> {
        let (among, ids) = among("progress.asset_id", only);
        let mut statement = connection.prepare(&format!(
            r#"
            SELECT assets.path, assets.asset_id, progress.percent, progress.last_opened_at
            FROM asset_progress progress
            JOIN assets ON assets.asset_id = progress.asset_id
            WHERE assets.repo_id = ? AND progress.status != ? {among}
            "#
        ))?;
        let wanted = [repo_id.as_str(), RESTARTED]
            .into_iter()
            .chain(ids.as_deref());
        let mut rows = statement.query(rusqlite::params_from_iter(wanted))?;
        while let Some(row) = rows.next()? {
            let value = if key == "progressPercent" {
                serde_json::json!(row.get::<_, f64>(2)?)
            } else {
                serde_json::Value::String(row.get(3)?)
            };
            if let Some(value) = MetadataValue::of(&value) {
                self.by_path.insert(row.get(0)?, value.clone());
                self.by_asset.insert(row.get(1)?, value);
            }
        }
        Ok(())
    }
}

/// 排序要读的几项。
pub(in super::super) trait SortableEntry {
    fn is_directory(&self) -> bool;
    fn name(&self) -> &str;
    fn path(&self) -> &str;
    /// 修改时间，从 1970 年起的纳秒数；读不懂时没有。
    fn modified_ns(&self) -> Option<i64>;
    fn size_bytes(&self) -> Option<i64>;
    fn extension(&self) -> Option<&str>;
    /// 素材 id。普通目录的条目这时还没有对上素材，按路径找元数据。
    fn asset_id(&self) -> Option<&str>;

    /// 在搜索索引里的编号。
    fn doc(&self) -> Option<i64> {
        None
    }

    /// 自己就带着的元数据值，里面的 `None` 是没有填；外面的 `None` 是要另外读。
    fn stored(&self, _key: &str) -> Option<Option<MetadataValue>> {
        None
    }
}

macro_rules! sortable_entry {
    ($entry:ty, $directory:expr, $asset:expr) => {
        impl SortableEntry for $entry {
            fn is_directory(&self) -> bool {
                $directory(self)
            }

            fn name(&self) -> &str {
                &self.name
            }

            fn path(&self) -> &str {
                &self.path
            }

            fn modified_ns(&self) -> Option<i64> {
                self.modified_at.as_deref().and_then(time_ns)
            }

            fn size_bytes(&self) -> Option<i64> {
                self.size_bytes
            }

            fn extension(&self) -> Option<&str> {
                self.extension.as_deref()
            }

            fn asset_id(&self) -> Option<&str> {
                $asset(self)
            }
        }
    };
}

sortable_entry!(
    FileSystemEntry,
    |entry: &FileSystemEntry| matches!(entry.kind, FileSystemEntryKind::Directory),
    |_| None
);
sortable_entry!(
    FileBrowserEntry,
    |entry: &FileBrowserEntry| entry.kind == "directory",
    (|entry| entry.asset_id.as_deref()) as fn(&FileBrowserEntry) -> Option<&str>
);

impl SortableEntry for Selected {
    fn is_directory(&self) -> bool {
        false
    }

    fn name(&self) -> &str {
        &self.asset.filename
    }

    fn path(&self) -> &str {
        &self.asset.path
    }

    fn modified_ns(&self) -> Option<i64> {
        time_ns(&self.asset.modified_at)
    }

    fn size_bytes(&self) -> Option<i64> {
        Some(self.asset.size_bytes)
    }

    fn extension(&self) -> Option<&str> {
        Some(&self.asset.extension)
    }

    fn asset_id(&self) -> Option<&str> {
        Some(&self.asset.asset_id)
    }
}

/// 按 `sort` 排目录条目；没有排序时保持原来的顺序。
///
/// 比较分三步：文件夹始终在文件前面；再比所选字段，方向只作用在这一步，没有值的两个方向都排在最后；
/// 分不出先后的按名称、再按路径，保证每一页的切分稳定。
pub(super) fn sort_directory_entries<T: SortableEntry>(
    entries: &mut [T],
    sort: Option<&DirectorySort>,
    values: &MetadataValues,
) {
    let Some(sort) = sort else {
        return;
    };
    entries.sort_by_cached_key(|entry| RowKey {
        directory: Reverse(entry.is_directory()),
        fields: vec![FieldKey::of(entry, sort, values)],
        name: NameKey::new(entry.name()),
        path: entry.path().to_string(),
    });
}

/// 没有指定排序时的默认次序：文件夹在前，再按路径。
pub(super) fn sort_by_path(entries: &mut [FileSystemEntry]) {
    entries.sort_by(|left, right| {
        right
            .is_directory()
            .cmp(&left.is_directory())
            .then_with(|| NameKey::new(&left.path).cmp(&NameKey::new(&right.path)))
    });
}

/// 时间换成从 1970 年起的纳秒数，比较和存都快。装不下的（1677 年以前、2262 年以后）停在两头。
fn nanoseconds(time: OffsetDateTime) -> i64 {
    let at = time.unix_timestamp_nanos();
    at.clamp(i64::MIN.into(), i64::MAX.into()) as i64
}

pub(in super::super) fn time_ns(text: &str) -> Option<i64> {
    parse_rfc3339_timestamp(text).map(nanoseconds)
}

fn shuffled(seed: u64, path: &str) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (seed, path).hash(&mut hasher);
    hasher.finish()
}

/// 有值的按方向比，没有值的总在后面。
fn directed<K: Ord>(left: Option<K>, right: Option<K>, descending: bool) -> Ordering {
    match (left, right) {
        (Some(left), Some(right)) if descending => right.cmp(&left),
        (Some(left), Some(right)) => left.cmp(&right),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

/// 名字和路径的比较键：不分大小写，连着的数字按大小比，`2.jpg` 在 `10.jpg` 前面，一页一张的图翻起来才接得上。
#[derive(PartialEq, Eq)]
struct NameKey(String);

impl NameKey {
    fn new(text: &str) -> Self {
        Self(folded(text))
    }
}

impl PartialOrd for NameKey {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for NameKey {
    fn cmp(&self, other: &Self) -> Ordering {
        natural_cmp(&self.0, &other.0)
    }
}

fn folded(text: &str) -> String {
    text.to_lowercase()
}
