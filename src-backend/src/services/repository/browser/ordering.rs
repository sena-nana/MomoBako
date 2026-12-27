//! 目录列表的排序：把请求里的 `sort` 收成固定的字段和方向，再排目录条目。
//!
//! 排序在分页以前做，同一个目录各页才接得上。普通目录和回收站的条目类型不同，共用同一套比较规则。

use std::cmp::{Ordering, Reverse};

use super::*;
use crate::services::repository::asset_group::natural_cmp;
use crate::services::repository::progress::{
    load_stored_progress, overlay_progress, related_metadata_keys, PROGRESS_KEYS, RESTARTED,
};

/// 一次按编号查多少件。
const ID_BATCH: usize = 500;

/// 能排的字段。
#[derive(Clone, Debug, Eq, PartialEq)]
enum SortField {
    Name,
    Path,
    /// 每次查询换一个种子，同一次里次序固定。
    Random(u64),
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
            "asset.addedAt" => SortField::Metadata("addedToLibraryAt".to_string()),
            "rating" => SortField::Metadata("rating".to_string()),
            "random" => SortField::Random(
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map_or(0, |now| now.as_nanos() as u64),
            ),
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

    /// 按元数据排时先把这些素材（`None` 是整个资源库）这个键的值读出来；按别的字段排不读库。
    pub(super) fn load_values(
        &self,
        connection: &Connection,
        repo_id: &str,
        only: Option<&[String]>,
    ) -> Result<MetadataValues, String> {
        let SortField::Metadata(key) = &self.field else {
            return Ok(MetadataValues::default());
        };
        MetadataValues::load(connection, repo_id, key, only).map_err(db_error)
    }
}

/// 依次比较的几个排序，连同要用的元数据值。
pub(in super::super) struct DirectorySorts(Vec<(DirectorySort, MetadataValues)>);

impl DirectorySorts {
    pub(in super::super) fn load(
        connection: &Connection,
        repo_id: &str,
        sorts: &[SearchSort],
    ) -> Result<Self, String> {
        Self::load_among(connection, repo_id, sorts, None)
    }

    /// 只读这些素材（`None` 是整个库）的值。
    pub(in super::super) fn load_among(
        connection: &Connection,
        repo_id: &str,
        sorts: &[SearchSort],
        only: Option<&[String]>,
    ) -> Result<Self, String> {
        sorts
            .iter()
            .map(|sort| {
                let sort = DirectorySort::parse(sort)?;
                let values = match &sort.field {
                    SortField::Metadata(key) => {
                        MetadataValues::load_by_asset(connection, repo_id, key, only)
                    }
                    _ => Ok(MetadataValues::default()),
                };
                Ok((sort, values.map_err(db_error)?))
            })
            .collect::<Result<_, String>>()
            .map(Self)
    }
}

impl DirectorySorts {
    /// 排已经按路径排好的条目。排序是稳定的，分不出先后的就还是路径的次序，和 [`sort_selected`] 结果一样。
    pub(in super::super) fn sort_ordered<T: SortableEntry>(&self, items: &mut [T]) {
        if self.0.is_empty() {
            return;
        }
        items.sort_by_cached_key(|item| {
            let keys = self.0.iter();
            keys.map(|(sort, values)| FieldKey::of(item, sort, values))
                .collect::<Vec<_>>()
        });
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
    Time(OffsetDateTime),
    Size(i64),
    Shuffled(u64),
    Metadata(&'a MetadataValue),
}

impl<'a> FieldKey<'a> {
    fn of<T: SortableEntry>(entry: &T, sort: &DirectorySort, values: &'a MetadataValues) -> Self {
        let value = match &sort.field {
            SortField::Name => Some(FieldValue::Name(NameKey::new(entry.name()))),
            SortField::Path => Some(FieldValue::Name(NameKey::new(entry.path()))),
            SortField::Random(seed) => Some(FieldValue::Shuffled(shuffled(*seed, entry.path()))),
            SortField::ModifiedAt => entry
                .modified_at()
                .and_then(parse_rfc3339_timestamp)
                .map(FieldValue::Time),
            SortField::SizeBytes => entry.size_bytes().map(FieldValue::Size),
            SortField::Extension => entry.extension().map(folded).map(FieldValue::Text),
            SortField::Metadata(_) => match entry.asset_id() {
                Some(asset_id) => values.by_asset.get(asset_id),
                None => values.by_path.get(entry.path()),
            }
            .map(FieldValue::Metadata),
        };
        Self {
            value,
            descending: sort.descending && !matches!(sort.field, SortField::Random(_)),
        }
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
enum MetadataValue {
    Number(f64),
    Time(OffsetDateTime),
    Text(String),
}

impl MetadataValue {
    /// 空文字、空数组和 `null` 算没有值。写成文字的数字按数字比。
    fn of(value: &serde_json::Value) -> Option<Self> {
        if let Some(number) = json_value_to_f64(value) {
            return Some(Self::Number(number));
        }
        if let Some(time) = json_value_to_timestamp(value) {
            return Some(Self::Time(time));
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
}

impl MetadataValues {
    /// 只按素材编号找时用。和别的键、和进度都没关系的键一行就是一个值，不用对着素材表凑路径，整库读快一半多。
    fn load_by_asset(
        connection: &Connection,
        repo_id: &str,
        key: &str,
        only: Option<&[String]>,
    ) -> Result<Self, rusqlite::Error> {
        let plain = related_metadata_keys(key).is_empty() && !PROGRESS_KEYS.contains(&key);
        if only.is_some() || !plain {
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
        repo_id: &str,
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
            let wanted = [repo_id, key].into_iter().chain(related.iter().copied());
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
        repo_id: &str,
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
        let wanted = [repo_id, RESTARTED].into_iter().chain(ids.as_deref());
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
    fn modified_at(&self) -> Option<&str>;
    fn size_bytes(&self) -> Option<i64>;
    fn extension(&self) -> Option<&str>;
    /// 素材 id。普通目录的条目这时还没有对上素材，按路径找元数据。
    fn asset_id(&self) -> Option<&str>;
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

            fn modified_at(&self) -> Option<&str> {
                self.modified_at.as_deref()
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

    fn modified_at(&self) -> Option<&str> {
        Some(&self.asset.modified_at)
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
