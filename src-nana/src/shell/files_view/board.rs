//! 文件列表的卡片仓：本目录每一张卡片的投影，以及两组卡片排好的行。
//!
//! 同步时把可见的文件行投影成卡片，按条目键写进卡片仓（[`Cards`]），只写变了的那几张；
//! 两组卡片（文件夹、文件）按展示方式和列表宽度排成行，行的身份没变时不写，虚拟列表不动。
//!
//! 算法：每条文件行先算一个指纹（卡片读到的字段），指纹没变就沿用上一份卡片（同一个 `Arc`），
//! 所以一批缩略图到达时只重算到达的那几张；卡片仓按「同一份卡片、选中和放置态相同」逐张比较，
//! 键的顺序没变时只 `set` 变了的那几张，增删或换序时整体写一次（只有建出来的卡片会重读）。

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use nana_ui::runtime::view::{Signal, StoreList, StorePath, signal, store};

use super::super::ShellViewModel;
use super::super::files::{
    DisplayMode, FileContext, FileRow, FilesState, Folded, LibraryRows, RowList, SortField, fold,
};
use super::super::gather::GatherState;
use super::super::library_badge::Badges;
use super::super::library_fields::library_fields;
use super::super::library_summary::Summaries;
use super::super::motion::Formats;
use super::super::plugin_ui::{PluginUis, Preferences};
use super::cards::{CardFace, CardView, Cards, Notice, card_key};
use super::columns::{self, HeaderLook};
use super::virtual_rows::{self, GroupLines, GroupShape, Packing};
use crate::theme_map::tiers;
use nana_ui_core::SpacingStep;

/// 一组卡片的排法和行。
#[derive(Clone, Copy)]
pub(super) struct GroupSignals {
    pub shape: Signal<GroupShape>,
    pub lines: Signal<GroupLines>,
}

/// 卡片仓和两组卡片的信号。句柄可复制，值在主区块的常驻作用域里。
#[derive(Clone, Copy)]
pub(super) struct BoardSignals {
    pub cards: Cards,
    /// 第 0 组是文件夹，第 1 组是文件；分类视图和智能文件夹不分组，全在第 1 组。
    pub groups: [GroupSignals; 2],
    /// 列表模式的列头。
    pub header: Signal<HeaderLook>,
    cache: Signal<BoardCache>,
}

/// 上次同步留下的东西：每条行的指纹和卡片、写进卡片仓的卡片，以及上次排行用的输入。
#[derive(Default)]
struct BoardCache {
    faces: HashMap<Arc<str>, (u64, Arc<CardFace>)>,
    cards: Vec<CardView>,
    packed: [Option<PackInput>; 2],
    /// 上次整份投影时列表的样子，没变就只改变了的卡片。
    listing: Option<Listing>,
    /// 已经看过的 [`RowList::edits`] 条数。
    seen: usize,
    places: Places,
    selected: Vec<String>,
    primary: Option<String>,
    fields: Vec<String>,
    columns: Arc<[SortField]>,
    presence: GroupPresence,
}

/// 带版本的那份行里，每一行画在哪张卡片上。
#[derive(Default)]
struct Places {
    /// 按行的下标。视图没列出来的没有。
    card_of: Vec<Option<usize>>,
    /// 折着的卡片：领头的和按组内次序的成员，都是行的下标。
    folded: HashMap<usize, (usize, Vec<usize>)>,
}

impl Places {
    fn of(rows: &[FileRow], cards: &[Folded<'_>]) -> Self {
        // 卡片借的就是这份行，按地址算出下标，不用再按路径找一遍。
        let base = rows.as_ptr().addr();
        let at = |row: &FileRow| (std::ptr::from_ref(row).addr() - base) / size_of::<FileRow>();
        let mut places = Self {
            card_of: vec![None; rows.len()],
            folded: HashMap::new(),
        };
        for (index, card) in cards.iter().enumerate() {
            for row in &card.members {
                places.card_of[at(row)] = Some(index);
            }
            if card.grouped() {
                let members = card.members.iter().map(|row| at(row)).collect();
                places.folded.insert(index, (at(card.lead), members));
            }
        }
        places
    }

    /// 第 `card` 张卡片现在由哪些行组成。
    fn folded<'a>(&self, card: usize, row: usize, rows: &'a [FileRow]) -> Folded<'a> {
        match self.folded.get(&card) {
            Some((lead, members)) => Folded {
                lead: &rows[*lead],
                members: members.iter().map(|at| &rows[*at]).collect(),
            },
            None => Folded {
                lead: &rows[row],
                members: vec![&rows[row]],
            },
        }
    }
}

/// 决定每张卡片和排法的东西，选择和 [`RowList::edits`] 除外。只有带版本的行才有。
#[derive(PartialEq)]
struct Listing {
    version: u64,
    /// 折不折组，和视图只列哪些。
    folds: bool,
    view: Option<(String, u64)>,
    packing: Packing,
    timeline: bool,
    drop_folder: Option<String>,
    dragged: Vec<String>,
    plugins: u64,
    /// 标着「刚收进来」的是哪一批。
    fresh: Option<String>,
}

impl Listing {
    fn of(model: &ShellViewModel, ctx: &FileContext, drop_folder: Option<&str>) -> Option<Self> {
        let files = &model.files;
        // 「放在这里」这类说明插在素材前面，有它时整份投影。
        let rows = versioned(files, ctx).filter(|_| Notice::face(model).is_none())?;
        let mut plugins = DefaultHasher::new();
        for plugin in &model.admin.plugins {
            (
                &plugin.plugin_id,
                &plugin.version,
                &plugin.status,
                plugin.enabled,
            )
                .hash(&mut plugins);
        }
        Some(Self {
            version: rows.version(),
            folds: files.folds_groups(),
            view: files.view_version(),
            packing: Packing::of(model, ctx),
            timeline: super::timeline::showing(model),
            drop_folder: drop_folder.map(str::to_string),
            dragged: model.input.dragged_paths.clone(),
            plugins: plugins.finish(),
            fresh: model.gather.fresh_batch(),
        })
    }
}

/// 现在画的是哪一份带版本的行。普通目录和回收站不带。
fn versioned<'a>(files: &'a FilesState, ctx: &FileContext) -> Option<&'a RowList> {
    if ctx.smart_folder {
        Some(&files.virtual_rows)
    } else if ctx.category_virtual || (!ctx.trash && files.library_rows == LibraryRows::Files) {
        Some(&files.category_rows)
    } else {
        None
    }
}

/// 排行用到的输入：每张卡片的键和影响排法的几样，加上排行条件。
#[derive(Clone, PartialEq)]
struct PackInput {
    cards: Vec<(Arc<str>, PackFacts)>,
    packing: Packing,
}

/// 一张卡片影响排法的几样：画出来的和原始的宽高比、小字行数、收集日期、成不成组、有没有画面、由谁画。
type PackFacts = (u32, u32, usize, Option<i64>, bool, bool, u64);

fn pack_facts(face: &CardFace) -> PackFacts {
    (
        face.aspect().to_bits(),
        face.ratio().to_bits(),
        face.body_lines(),
        face.collected,
        face.group.is_some(),
        face.pictureless(),
        face.tile_stamp(),
    )
}

/// 两组卡片的展示有没有内容：文件夹、文件各有几张。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct GroupPresence {
    pub directories: bool,
    pub files: bool,
}

impl BoardSignals {
    /// 在常驻作用域里建空的卡片仓和两组的信号；第一次 [`Self::write`] 写入内容。
    pub(super) fn new() -> Self {
        let group = || GroupSignals {
            shape: signal(GroupShape::default()),
            lines: signal(GroupLines::default()),
        };
        Self {
            cards: store(Vec::new()),
            groups: [group(), group()],
            header: signal(HeaderLook::default()),
            cache: signal(BoardCache::default()),
        }
    }

    /// 投影可见的文件行，只写变了的卡片和行。返回两组各有没有卡片。
    pub(super) fn write(&self, model: &ShellViewModel) -> GroupPresence {
        if self.cache.defined_at().is_none() {
            return GroupPresence::default();
        }
        let mut cache = BoardCache::default();
        self.cache.update(|slot| std::mem::swap(slot, &mut cache));
        let presence = self.project(model, &mut cache);
        self.cache.update(|slot| *slot = cache);
        presence
    }

    fn project(&self, model: &ShellViewModel, cache: &mut BoardCache) -> GroupPresence {
        let ctx = FileContext::from_model(model);
        // 条目拖动的放下目标由这里画；系统文件拖到目录卡片上时，悬停样子由 NanaUI 画在那张卡片上。
        let drop_folder = model
            .input
            .internal_active
            .then(|| model.input.hover_folder.as_deref())
            .flatten();
        let dragged = &model.input.dragged_paths;
        let listing = Listing::of(model, &ctx, drop_folder);
        if listing.is_some() && listing == cache.listing && self.patch(model, &ctx, cache) {
            self.write_header(model, &ctx, cache);
            return cache.presence;
        }
        let rows = model.files.listed_rows(&ctx);
        let picked = picked_paths(&model.files);
        // 列表模式多出资源库类型声明的列；别的展示方式不画字段，不用算。
        let mode = model.files.layout();
        let fields = if mode.is_list() {
            library_fields(&model.admin.plugins, rows.iter().copied()).columns
        } else {
            Vec::new()
        };
        let maker = FaceMaker::of(model, &fields);
        let folded = fold(rows, model.files.folds_groups());
        let mut faces = HashMap::with_capacity(folded.len());
        let cards = folded
            .iter()
            .map(|card| {
                let row = card.lead;
                let print = maker.fingerprint(card);
                let key = row.key();
                let face = match cache.faces.get(key.as_str()) {
                    Some((known, face)) if *known == print => face.clone(),
                    _ => Arc::new(maker.face(card)),
                };
                faces.insert(face.key.clone(), (print, face.clone()));
                CardView {
                    selected: card
                        .members
                        .iter()
                        .any(|row| picked.contains(row.path.as_str())),
                    drop_target: row.kind == "directory" && drop_folder == Some(row.path.as_str()),
                    dragged: card.members.iter().any(|row| dragged.contains(&row.path)),
                    face,
                }
            })
            .collect::<Vec<_>>();
        // 「放在这里」和「库里有了」排在素材前面。
        let notice = Notice::face(model).map(|face| {
            let same = cache
                .cards
                .iter()
                .find(|card| card.face.notice == face.notice && card.face.preview == face.preview);
            CardView {
                face: same.map_or_else(|| Arc::new(face), |card| card.face.clone()),
                selected: false,
                drop_target: false,
                dragged: false,
            }
        });
        let cards = notice.into_iter().chain(cards).collect();
        cache.faces = faces;
        self.write_cards(cache, cards);
        let virtual_view = ctx.is_virtual();
        let (directories, files): (Vec<_>, Vec<_>) = if super::timeline::showing(model) {
            // 时间线自己排行，只用卡片仓。
            (Vec::new(), Vec::new())
        } else if virtual_view {
            (
                Vec::new(),
                cache.cards.iter().map(|card| card.face.clone()).collect(),
            )
        } else {
            cache
                .cards
                .iter()
                .map(|card| card.face.clone())
                .partition(|face| &*face.kind == "directory")
        };
        let presence = GroupPresence {
            directories: !directories.is_empty(),
            files: !files.is_empty(),
        };
        let mut packing = Packing::of(model, &ctx);
        let columns = if mode.is_list() {
            columns::fit(&fields, packing.width)
        } else {
            Arc::default()
        };
        let known = versioned(&model.files, &ctx).filter(|_| listing.is_some());
        cache.seen = known.map_or(0, |rows| rows.edits().len());
        cache.places = known.map_or_else(Places::default, |rows| Places::of(rows, &folded));
        cache.listing = listing;
        cache.selected.clone_from(&model.files.selected);
        cache.primary.clone_from(&model.files.primary);
        cache.fields = fields;
        cache.columns = columns.clone();
        cache.presence = presence;
        self.write_header(model, &ctx, cache);
        packing.columns = columns;
        for (index, (faces, packing)) in [directories, files]
            .into_iter()
            .zip(packing.groups())
            .enumerate()
        {
            let input = PackInput {
                cards: faces
                    .iter()
                    .map(|face| (face.key.clone(), pack_facts(face)))
                    .collect(),
                packing,
            };
            if cache.packed[index].as_ref() == Some(&input) {
                continue;
            }
            let (shape, lines) = virtual_rows::pack(&faces, &input.packing);
            self.groups[index].shape.try_set_if_changed(shape);
            self.groups[index].lines.try_set_if_changed(lines);
            cache.packed[index] = Some(input);
        }
        presence
    }

    fn write_header(&self, model: &ShellViewModel, ctx: &FileContext, cache: &BoardCache) {
        let presence = cache.presence;
        self.header.try_set_if_changed(HeaderLook::of(
            model,
            ctx,
            model.files.layout().is_list() && (presence.directories || presence.files),
            cache.columns.clone(),
        ));
    }

    /// 列表没换，只改动过的行和选择变了的卡片。几万行时单击、缩略图写回都走这里。
    /// 有卡片的高度会跟着变时返回 `false`，由整份投影重新排。
    fn patch(&self, model: &ShellViewModel, ctx: &FileContext, cache: &mut BoardCache) -> bool {
        let files = &model.files;
        let Some(rows) = versioned(files, ctx) else {
            return false;
        };
        let edits = rows.edits();
        if cache.places.card_of.len() != rows.len() || edits.len() < cache.seen {
            return false;
        }
        let keyed = self.cards.keyed(card_key as fn(&CardView) -> Arc<str>);
        let fields = std::mem::take(&mut cache.fields);
        let maker = FaceMaker::of(model, &fields);
        let timeline = super::timeline::showing(model);
        // 一组里改了几行也只重画一次。
        let mut drawn = HashSet::new();
        for &index in &edits[cache.seen..] {
            let Some(&place) = cache.places.card_of.get(index) else {
                return false;
            };
            // 视图没列出来的不用画。
            let Some(place) = place.filter(|place| drawn.insert(*place)) else {
                continue;
            };
            let Some(old) = cache.cards.get(place) else {
                return false;
            };
            let folded = cache.places.folded(place, index, rows);
            let print = maker.fingerprint(&folded);
            let face = Arc::new(maker.face(&folded));
            if !timeline && pack_facts(&face) != pack_facts(&old.face) {
                return false;
            }
            let card = CardView {
                face: face.clone(),
                ..old.clone()
            };
            keyed.at(&card.face.key).set(card.clone());
            cache.cards[place] = card;
            cache.faces.insert(face.key.clone(), (print, face));
        }
        cache.seen = edits.len();
        cache.fields = fields;
        if cache.selected != files.selected || cache.primary != files.primary {
            let picked = picked_paths(files);
            for (index, card) in cache.cards.iter_mut().enumerate() {
                let selected = match cache.places.folded.get(&index) {
                    Some((_, members)) => {
                        let mut members = members.iter();
                        members.any(|at| picked.contains(rows[*at].path.as_str()))
                    }
                    None => picked.contains(&*card.face.path),
                };
                if card.selected != selected {
                    card.selected = selected;
                    keyed.at(&card.face.key).set(card.clone());
                }
            }
            cache.selected.clone_from(&files.selected);
            cache.primary.clone_from(&files.primary);
        }
        true
    }

    /// 写卡片仓：键的顺序没变时只写变了的那几张；增删或换序时整体写一次。
    fn write_cards(&self, cache: &mut BoardCache, cards: Vec<CardView>) {
        let same_keys = cache.cards.len() == cards.len()
            && cache
                .cards
                .iter()
                .zip(&cards)
                .all(|(old, new)| old.face.key == new.face.key);
        if same_keys {
            let keyed = self.cards.keyed(card_key as fn(&CardView) -> Arc<str>);
            for (old, new) in cache.cards.iter().zip(&cards) {
                if !old.same_as(new) {
                    keyed.at(&new.face.key).set(new.clone());
                }
            }
        } else {
            self.cards.set(cards.clone());
        }
        cache.cards = cards;
    }
}

/// 多选路径加主选。主选不在多选里时也算选中。
fn picked_paths(files: &FilesState) -> HashSet<&str> {
    files
        .selected
        .iter()
        .map(String::as_str)
        .chain(files.primary.as_deref())
        .collect()
}

/// 由文件行算出卡片要用到的东西。整份投影和只改几张走同一份，免得画出来的不一样。
struct FaceMaker<'a> {
    /// 类型声明了摘要的，卡片多一行；它跟着元数据变，算进卡片指纹。
    summaries: Summaries,
    badges: Badges,
    trash: bool,
    formats: Formats,
    mode: DisplayMode,
    fields: &'a [String],
    uis: &'a PluginUis,
    chosen: &'a Preferences,
    gather: &'a GatherState,
}

impl<'a> FaceMaker<'a> {
    fn of(model: &'a ShellViewModel, fields: &'a [String]) -> Self {
        Self {
            summaries: Summaries::of(&model.admin.plugins),
            badges: Badges::of(&model.admin.plugins),
            trash: FileContext::from_model(model).trash,
            formats: Formats::of(model),
            mode: model.files.layout(),
            fields,
            uis: &model.admin.plugin_uis,
            chosen: &model.player.preferences,
            gather: &model.gather,
        }
    }

    fn face(&self, card: &Folded<'_>) -> CardFace {
        let row = card.lead;
        CardFace::of(row)
            .with_library(self.summary(row))
            .with_badge(self.badges.line(row))
            .with_fields(row, self.fields)
            .with_group(card)
            .with_tools(
                row,
                card.grouped(),
                self.trash,
                &self.formats,
                self.fresh(row),
            )
            .with_tile(row, self.uis, self.chosen)
            .with_collected(virtual_rows::collected_day(row, self.mode))
    }

    /// 类型声明的摘要。内容还没读到时占一行空白。
    fn summary(&self, row: &FileRow) -> String {
        if row.blank() && self.summaries.declares(row) {
            return "\u{a0}".to_string();
        }
        self.summaries.line(row)
    }

    fn fresh(&self, row: &FileRow) -> bool {
        !self.trash && self.gather.is_fresh(&row.path)
    }

    /// 卡片读到的字段的指纹。像素按缓冲区地址和长度认：缩略图像素整份替换，不原地改。
    fn fingerprint(&self, card: &Folded<'_>) -> u64 {
        let row = card.lead;
        let mut hasher = DefaultHasher::new();
        let tile = self
            .uis
            .tile(row.asset_kind.as_deref(), self.chosen)
            .filter(|_| !card.grouped());
        if let Some(tile) = tile {
            // 模板读到的内容变了，或者换过插件，才重算这张卡片。
            (self.uis.fields_stamp(), tile.stamp).hash(&mut hasher);
            tile.reads.hash(row, &mut hasher);
        }
        virtual_rows::collected_day(row, self.mode).hash(&mut hasher);
        if card.grouped() {
            // 成员的名字、时长和封面都画在组的卡片上。
            row.asset_group.hash(&mut hasher);
            for row in &card.members {
                hash_row(row, &mut hasher);
                row.metadata.get("durationMs").hash(&mut hasher);
                row.metadata.get("frameCount").hash(&mut hasher);
                row.metadata.get("progressPercent").hash(&mut hasher);
            }
        }
        for key in self.fields {
            key.hash(&mut hasher);
            row.metadata.get(key).hash(&mut hasher);
        }
        (self.trash, self.fresh(row)).hash(&mut hasher);
        self.formats.plays(row).hash(&mut hasher);
        for key in ["rating", "durationMs", "frameCount"] {
            row.metadata.get(key).hash(&mut hasher);
        }
        row.asset_id.hash(&mut hasher);
        self.summary(row).hash(&mut hasher);
        self.badges.line(row).hash(&mut hasher);
        hash_row(row, &mut hasher);
        hasher.finish()
    }
}

fn hash_row(row: &FileRow, hasher: &mut DefaultHasher) {
    row.blank().then_some(row.content).hash(hasher);
    row.kind.hash(hasher);
    row.path.hash(hasher);
    row.name.hash(hasher);
    row.extension.hash(hasher);
    row.size_label.hash(hasher);
    row.modified_at.hash(hasher);
    row.hardlink_state.hash(hasher);
    row.thumbnail_path.hash(hasher);
    row.texture_ready.hash(hasher);
    row.pixel_width.hash(hasher);
    row.pixel_height.hash(hasher);
}

/// 还没有布局回报时，按窗口宽估算列表内容宽：减去侧栏、主区左右各一档 `Page`、详情 300 和两列间距（选中了东西详情才在）、
/// 卡片两侧的发丝边和列表左右内边距。窗口不超过 900 时详情排到下面，不再减详情宽。
pub(crate) fn estimated_list_width(model: &ShellViewModel) -> f32 {
    let workspace = &model.workspace;
    let sidebar = if workspace.sidebar_collapsed {
        0.0
    } else {
        workspace.sidebar_width
    };
    let detail =
        if !super::detail::shown(model) || model.viewport_width <= super::STACKED_VIEWPORT_PX {
            0.0
        } else {
            super::DETAIL_WIDTH + super::DETAIL_GAP
        };
    let main_padding = tiers::space_px(SpacingStep::Page) * 2.0;
    let card_border = tiers::hairline_px() * 2.0;
    (model.viewport_width
        - sidebar
        - main_padding
        - detail
        - card_border
        - super::grid::LIST_PADDING_X * 2.0)
        .max(virtual_rows::MASONRY_COLUMN)
}
