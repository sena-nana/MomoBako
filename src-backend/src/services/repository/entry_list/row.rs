//! 清单里一行的来历：素材自己的几项，搜索索引照它存，逐条看的素材也照它算，两边才对得上。

use super::super::asset_group::{natural_key, GroupSeed};
use super::super::browser::{time_ns, MetadataValue, SortableEntry};
use super::super::conditions::{time_value, Subject};
use super::super::*;

/// 排序常用的一项元数据，存在行里，不用再读元数据表。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in super::super) enum SortValue {
    Empty,
    Number(f64),
    /// 从 1970 年起的纳秒数。
    Time(i64),
    /// 文字之类放不进来的，排序时去读元数据。
    Elsewhere,
}

impl SortValue {
    fn of(value: Option<&serde_json::Value>) -> Self {
        match value.and_then(MetadataValue::of) {
            None => Self::Empty,
            Some(MetadataValue::Number(number)) => Self::Number(number),
            Some(MetadataValue::Time(time)) => Self::Time(time),
            Some(MetadataValue::Text(_)) => Self::Elsewhere,
        }
    }
}

/// 一件素材列出来要用的内容，排序也从这里取。
pub(in super::super) struct ListRow {
    /// 在搜索索引里的编号，逐条看出来的没有。
    pub(in super::super) doc: Option<i64>,
    pub(in super::super) asset_id: String,
    pub(in super::super) path: String,
    /// 和路径最后一段一样时没有。
    pub(in super::super) name: Option<String>,
    pub(in super::super) extension: String,
    pub(in super::super) kind: Option<Arc<str>>,
    pub(in super::super) size_bytes: i64,
    /// 修改时间，从 1970 年起的纳秒数；读不懂时没有。
    pub(in super::super) modified_ns: Option<i64>,
    /// 收集时间，没有或者读不懂时是修改时间。
    pub(in super::super) collected_at: String,
    /// 收集时间那一项自己的值，排序用。
    pub(in super::super) added: SortValue,
    pub(in super::super) rating: SortValue,
    pub(in super::super) aspect: Option<f64>,
    pub(in super::super) progress: Option<f64>,
    pub(in super::super) online: bool,
    pub(in super::super) work_folder: Option<String>,
    pub(in super::super) seed: Option<GroupSeed>,
}

impl ListRow {
    pub(in super::super) fn of(subject: &Subject<'_>, kinds: &AssetKinds) -> Self {
        let asset = subject.asset;
        let own_name = asset.path.rsplit('/').next() == Some(asset.filename.as_str());
        let collected = asset
            .added_to_library_at
            .as_ref()
            .filter(|at| time_value(at).is_some());
        Self {
            doc: None,
            asset_id: asset.asset_id.clone(),
            path: asset.path.clone(),
            name: (!own_name).then(|| asset.filename.clone()),
            extension: asset.extension.clone(),
            kind: subject.kind.map(Arc::from),
            size_bytes: asset.size_bytes,
            modified_ns: time_ns(&asset.modified_at),
            collected_at: collected.unwrap_or(&asset.modified_at).clone(),
            added: SortValue::of(subject.metadata.get("addedToLibraryAt")),
            rating: SortValue::of(subject.metadata.get("rating")),
            aspect: subject.ratio(),
            progress: subject
                .metadata
                .get("progressPercent")
                .and_then(serde_json::Value::as_f64),
            online: asset.is_virtual,
            work_folder: asset.work_folder.as_ref().map(|folder| folder.path.clone()),
            seed: kinds.group_seed(&asset.path, subject.kind, subject.metadata),
        }
    }

    /// 按路径排的键，见 [`natural_key`]。
    pub(in super::super) fn sort_key(&self) -> Vec<u8> {
        natural_key(&self.path.to_lowercase())
    }
}

impl SortableEntry for ListRow {
    fn is_directory(&self) -> bool {
        false
    }

    fn name(&self) -> &str {
        self.name
            .as_deref()
            .unwrap_or_else(|| self.path.rsplit('/').next().unwrap_or(&self.path))
    }

    fn path(&self) -> &str {
        &self.path
    }

    fn modified_ns(&self) -> Option<i64> {
        self.modified_ns
    }

    fn size_bytes(&self) -> Option<i64> {
        Some(self.size_bytes)
    }

    fn extension(&self) -> Option<&str> {
        Some(&self.extension)
    }

    fn asset_id(&self) -> Option<&str> {
        Some(&self.asset_id)
    }

    fn doc(&self) -> Option<i64> {
        self.doc
    }

    fn stored(&self, key: &str) -> Option<Option<MetadataValue>> {
        let value = match key {
            "addedToLibraryAt" => self.added,
            "rating" => self.rating,
            _ => return None,
        };
        match value {
            SortValue::Empty => Some(None),
            SortValue::Number(number) => Some(Some(MetadataValue::Number(number))),
            SortValue::Time(time) => Some(Some(MetadataValue::Time(time))),
            SortValue::Elsewhere => None,
        }
    }
}

/// 把索引里按路径排好的行和逐条看出来的行并成一列。
///
/// 索引的行按键从小到大来，逐条看的先排好，每来一行先放键比它小的。键相同的只差在前导零或大小写上，
/// 凑齐一段以后再按小写的路径、路径本身排，和 `browser::ordering` 的次序一样。
pub(super) struct Merged {
    rows: Vec<ListRow>,
    waiting: std::iter::Peekable<std::vec::IntoIter<(Vec<u8>, ListRow)>>,
    last: Vec<u8>,
    /// 和 `last` 键相同的一段从哪里开始。
    tied_from: usize,
}

impl Merged {
    pub(super) fn new(single: Vec<ListRow>) -> Self {
        let mut waiting = single
            .into_iter()
            .map(|row| (row.sort_key(), row))
            .collect::<Vec<_>>();
        waiting.sort_by(|(left, _), (right, _)| left.cmp(right));
        Self {
            rows: Vec::new(),
            waiting: waiting.into_iter().peekable(),
            last: Vec::new(),
            tied_from: 0,
        }
    }

    pub(super) fn push(&mut self, key: &[u8], row: ListRow) {
        while let Some((before, single)) =
            self.waiting.next_if(|(before, _)| before.as_slice() < key)
        {
            self.append(&before, single);
        }
        self.append(key, row);
    }

    pub(super) fn finish(mut self) -> Vec<ListRow> {
        while let Some((key, row)) = self.waiting.next() {
            self.append(&key, row);
        }
        self.settle_ties();
        self.rows
    }

    fn append(&mut self, key: &[u8], row: ListRow) {
        if self.last != key {
            self.settle_ties();
            self.last.clear();
            self.last.extend_from_slice(key);
        }
        self.rows.push(row);
    }

    /// 排好键相同的一段。
    fn settle_ties(&mut self) {
        let tied = &mut self.rows[self.tied_from..];
        if tied.len() > 1 {
            tied.sort_by_cached_key(|row| (row.path.to_lowercase(), row.path.clone()));
        }
        self.tied_from = self.rows.len();
    }
}
