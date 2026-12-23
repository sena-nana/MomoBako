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
use super::super::files::{FileContext, FileRow, FilesState, Folded, fold};
use super::super::library_fields::library_fields;
use super::super::plugin_ui::LoadedUi;
use super::cards::{CardFace, CardView, Cards, card_key};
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
        let rows = model.files.listed_rows(&ctx);
        let picked = picked_paths(&model.files);
        // 条目拖动的放下目标由这里画；系统文件拖到目录卡片上时，悬停样子由 NanaUI 画在那张卡片上。
        let drop_folder = model
            .input
            .internal_active
            .then(|| model.input.hover_folder.as_deref())
            .flatten();
        // ASMR 资源库插件开着时，ASMR 文件的卡片多一行摘要；它跟着元数据变，算进卡片指纹。
        let asmr = super::super::inspect_library::asmr_enabled(&model.admin.plugins);
        // 列表模式多出资源库类型声明的列；别的展示方式不画字段，不用算。
        let mode = model.files.layout();
        let fields = if mode.is_list() {
            library_fields(&model.admin.plugins, rows.iter().copied()).columns
        } else {
            Vec::new()
        };
        let (uis, chosen) = (&model.admin.plugin_uis, &model.player.preferences);
        let folded = fold(rows, model.files.folds_groups());
        let mut faces = HashMap::with_capacity(folded.len());
        let cards = folded
            .iter()
            .map(|card| {
                let row = card.lead;
                let library = if asmr {
                    super::super::inspect_library::file_summary(row)
                } else {
                    String::new()
                };
                let collected = virtual_rows::collected_day(row, mode);
                let tile = uis
                    .tile(row.asset_kind.as_deref(), chosen)
                    .filter(|_| !card.grouped());
                let print =
                    fingerprint(card, &library, &fields, collected, tile, uis.fields_stamp());
                let key = row.key();
                let face = match cache.faces.get(key.as_str()) {
                    Some((known, face)) if *known == print => face.clone(),
                    _ => Arc::new(
                        CardFace::of(row)
                            .with_library(library)
                            .with_fields(row, &fields)
                            .with_group(card)
                            .with_tile(row, uis, chosen)
                            .with_collected(collected),
                    ),
                };
                faces.insert(face.key.clone(), (print, face.clone()));
                CardView {
                    selected: card
                        .members
                        .iter()
                        .any(|row| picked.contains(row.path.as_str())),
                    drop_target: row.kind == "directory" && drop_folder == Some(row.path.as_str()),
                    face,
                }
            })
            .collect::<Vec<_>>();
        cache.faces = faces;
        self.write_cards(cache, cards);
        let virtual_view = ctx.is_virtual();
        let (directories, files): (Vec<_>, Vec<_>) = if virtual_view {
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
        self.header.try_set_if_changed(HeaderLook::of(
            model,
            &ctx,
            mode.is_list() && (presence.directories || presence.files),
            columns.clone(),
        ));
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

/// 卡片读到的字段的指纹。像素按缓冲区地址和长度认：缩略图像素整份替换，不原地改。
fn fingerprint(
    card: &Folded<'_>,
    library: &str,
    fields: &[String],
    collected: Option<i64>,
    tile: Option<&Arc<LoadedUi>>,
    declared: u64,
) -> u64 {
    let mut hasher = DefaultHasher::new();
    if let Some(tile) = tile {
        // 模板读到的内容变了，或者换过插件，才重算这张卡片。
        (declared, tile.stamp).hash(&mut hasher);
        tile.reads.hash(card.lead, &mut hasher);
    }
    collected.hash(&mut hasher);
    if card.grouped() {
        // 成员的名字、时长和封面都画在组的卡片上。
        card.lead.asset_group.hash(&mut hasher);
        for row in &card.members {
            hash_row(row, &mut hasher);
            row.metadata.get("durationMs").hash(&mut hasher);
            row.metadata.get("listeningProgress").hash(&mut hasher);
        }
    }
    let row = card.lead;
    for key in fields {
        key.hash(&mut hasher);
        row.metadata.get(key).hash(&mut hasher);
    }
    library.hash(&mut hasher);
    hash_row(row, &mut hasher);
    hasher.finish()
}

fn hash_row(row: &FileRow, hasher: &mut DefaultHasher) {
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

/// 还没有布局回报时，按窗口宽估算列表内容宽：减去侧栏、主区左右各一档 `Page`、详情 300 和两列间距、
/// 卡片两侧的发丝边和列表左右内边距。窗口不超过 900 时详情排到下面，不再减详情宽。
pub(crate) fn estimated_list_width(model: &ShellViewModel) -> f32 {
    let workspace = &model.workspace;
    let sidebar = if workspace.sidebar_collapsed {
        0.0
    } else {
        workspace.sidebar_width
    };
    let detail = if model.files.detail_hidden || model.viewport_width <= super::STACKED_VIEWPORT_PX
    {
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
