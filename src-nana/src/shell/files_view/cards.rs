//! 文件列表里的一张条目卡片。
//!
//! 自适应、网格和列表：白底、`Lg` 圆角、一根发丝边（常态透明），选中时底色混入 10% 强调色、
//! 边线混入 34% 强调色；外部或内部拖到文件夹上时是放置态。网格固定 148×190，
//! 自适应按缩略图宽高比算宽高，列表是缩略图、标题路径和右对齐元信息三栏。
//! 瀑布流、段落和版面以图为主，不画卡片底，见 `cards/tiles.rs`。
//! 卡片自己接 NanaUI 的 `PointerDragged`：拖动采样带着条目路径交给输入归约；卡片登记在拖动节点表里，
//! 目录卡片同时是条目拖放目标（`shell/pointer_gesture/targets.rs`）。
//!
//! 卡片常驻：按条目键建一次，字段绑在卡片仓里这一张的值上（[`CardView`]）。选中、放置态、
//! 标题、元信息和缩略图到达都只改这一张卡片的字段，别的卡片不动。外框尺寸跟着所在的行走，
//! 尺寸变了的卡片所在的行整行重建（见 `shell/files_view/virtual_rows.rs`）。

use std::sync::Arc;

use nana_ui::TextureSlotName;
use nana_ui::icons_tabler::{FILE, FILE_MUSIC, FOLDER, PHOTO, VIDEO};
use nana_ui::runtime::view::fields::{self, HiddenWhenEmpty};
use nana_ui::runtime::view::{
    AnyView, IntoView, Item, NodeRef, Store, StoreList, StorePath, node_ref, untrack, widget,
};
use nana_ui::runtime::{
    Activate, AlignSpec, ContentFit, JustifySpec, LengthSpec, ListItem, NodeStyle,
    PointerDragPhase, PointerDragged, RadiusTier, SecondaryPress, SemanticColorRole, SemanticPaint,
    Stack, Text, Thumbnail,
};
use nana_ui_core::{Icon, SemanticColorMix, SpacingStep, TextWeight};

use super::super::ShellMessage;
use super::super::field_labels::field_text;
use super::super::files::{DisplayMode, FileRow, FilesMessage, SortField, hardlink_label};
use super::super::input::{DragSample, InputMessage};
use super::super::plugin_ui::{self, LoadedUi, PluginUis, Preferences};
use super::super::pointer_gesture::{ENTRY_DRAG_PX, EntryKind, EntryNode, register_entry};
use super::bind::StyleField;
use super::columns;
use super::file_message;
use super::style::{self, PreviewPainter, Tone};
use crate::theme_map::tiers;

mod tiles;
pub(super) use tiles::{CAPTION_HEIGHT, CardLook, GroupFace, RING};

/// 卡片内边距的档（列表卡片左右另取 `Lg`）。
const CARD_PAD_STEP: SpacingStep = SpacingStep::Md;
/// 卡片内边距（默认主题），估算卡片高度用。
const CARD_PAD: f32 = tiers::space_px(CARD_PAD_STEP);
/// 卡片边框（默认主题），估算卡片高度用。
const CARD_BORDER: f32 = tiers::hairline_px();
/// 缩略图和标题区之间的间距档。
const TILE_GAP_STEP: SpacingStep = SpacingStep::Md;
/// 标题区里各行之间的间距档。
const LINE_GAP_STEP: SpacingStep = SpacingStep::Xs;
/// 卡片标题的行高倍数。
const TITLE_LEADING: f32 = 1.35;
/// 网格类卡片的标题区至少两行高：14px、1.35 倍行高的两行，取整到 38。
const TITLE_MIN_HEIGHT: f32 = 38.0;
/// 列表卡片的最小高度（`min-height: 72px`）。
pub(super) const LIST_MIN_HEIGHT: f32 = 72.0;

/// 网格类卡片的高度：上下边框、上下内边距、缩略图、间距、标题区，再加标题下每一行小字（行距加行高）。
pub(super) const fn tile_height(preview_height: f32, lines: usize) -> f32 {
    let line = tiers::space_px(LINE_GAP_STEP) + 12.0 * style::LINE_BODY;
    CARD_BORDER * 2.0
        + CARD_PAD * 2.0
        + preview_height
        + tiers::space_px(TILE_GAP_STEP)
        + TITLE_MIN_HEIGHT
        + lines as f32 * line
}

/// 一张卡片的外框尺寸：宽（0 表示撑满所在列）和高（0 表示随内容）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct CardBox {
    pub width: f32,
    pub height: f32,
    pub preview_width: f32,
    pub preview_height: f32,
    /// 以图为主的卡片怎么画；带边框的卡片为 `None`。
    pub look: Option<CardLook>,
}

impl CardBox {
    /// 按位比较用的五个数，行的身份里用它。
    pub(super) fn bits(&self) -> [u32; 5] {
        [
            self.look.map_or(0, |look| look as u32 + 1),
            self.width.to_bits(),
            self.height.to_bits(),
            self.preview_width.to_bits(),
            self.preview_height.to_bits(),
        ]
    }
}

/// 缩略图盒的样子：底色，加上已有纹理或类型图标（有纹理就不画图标）。
#[derive(Clone, Debug)]
pub(in crate::shell) struct PreviewLook {
    pub tone: Tone,
    /// 行引用的缩略图文件，有没有纹理都写：缩略图节点一直引用这个槽，宿主按挂着的缩略图节点决定解码哪些、
    /// 回收哪些（`thumbnail_cache.rs`）。没有纹理时节点藏着、不画。
    pub slot: Option<String>,
    /// 宿主已经登记了纹理的缩略图路径。
    pub texture: Option<String>,
    /// 没有纹理时画的类型图标。
    pub icon: Option<Icon>,
    /// 缩略图宽高比，夹到 0.55–2.4。
    pub aspect: f32,
}

impl Default for PreviewLook {
    fn default() -> Self {
        Self {
            tone: Tone::Placeholder,
            slot: None,
            texture: None,
            icon: None,
            aspect: 1.0,
        }
    }
}

/// 图标按几何指针比较。
impl PartialEq for PreviewLook {
    fn eq(&self, other: &Self) -> bool {
        self.tone == other.tone
            && self.slot == other.slot
            && self.texture == other.texture
            && self.icon.map(Icon::as_ptr) == other.icon.map(Icon::as_ptr)
            && self.aspect.to_bits() == other.aspect.to_bits()
    }
}

impl PreviewLook {
    /// 文件行的缩略图盒。没有缩略图时画类型图标。
    pub(in crate::shell) fn of(row: &FileRow) -> Self {
        let tone = if row.kind == "directory" {
            Tone::Folder
        } else {
            Tone::Placeholder
        };
        let slot = row
            .thumbnail_path
            .as_deref()
            .map(str::trim)
            .filter(|path| !path.is_empty())
            .map(str::to_string);
        let texture = slot.clone().filter(|_| row.texture_ready);
        let icon = texture.is_none().then(|| entry_icon(row));
        Self {
            tone,
            slot,
            texture,
            icon,
            aspect: aspect(row.pixel_width, row.pixel_height),
        }
    }

    /// 缩略图槽；行没有缩略图时为空串。有缩略图、还没有纹理时节点藏着。
    pub(in crate::shell) fn resource(&self) -> TextureSlotName {
        self.slot
            .as_deref()
            .map(super::super::thumbs::thumbnail_slot)
            .unwrap_or_default()
            .into()
    }
}

/// 模板的 `AssetImage` 用的写法：缩略图盒存进素材数据的 `_image`，再读回来。
impl PreviewLook {
    pub(in crate::shell) fn to_value(&self) -> serde_json::Value {
        serde_json::json!({
            "slot": self.slot,
            "ready": self.texture.is_some(),
            "icon": self.icon.map(|icon| icon.name()),
            "aspect": self.aspect,
        })
    }

    pub(in crate::shell) fn from_value(value: &serde_json::Value) -> Self {
        let slot = value["slot"].as_str().map(str::to_string);
        let texture = slot.clone().filter(|_| value["ready"] == true);
        let icon = value["icon"].as_str().unwrap_or(FILE.name());
        Self {
            tone: Tone::Placeholder,
            icon: texture.is_none().then(|| {
                [PHOTO, VIDEO, FILE_MUSIC]
                    .into_iter()
                    .find(|known| known.name() == icon)
                    .unwrap_or(FILE)
            }),
            slot,
            texture,
            aspect: value["aspect"].as_f64().unwrap_or(1.0) as f32,
        }
    }
}

/// 一张卡片由文件行算出的部分。行没变时卡片仓沿用上一份（同一个 `Arc`）。
#[derive(Clone, Debug)]
pub(super) struct CardFace {
    /// 条目键 `kind:path`，同名的文件和文件夹不会撞。
    pub key: Arc<str>,
    pub kind: Arc<str>,
    pub path: Arc<str>,
    pub name: String,
    /// 去掉扩展名的标题。
    pub title: String,
    /// 硬链接状态的说明，没有时为空。
    pub hardlink: &'static str,
    /// 列表右侧第一项：文件夹写「文件夹」，文件写扩展名或「文件」。
    pub kind_label: String,
    /// 列表右侧的大小：文件夹没有大小时写「目录项」，文件写「未知」。
    pub size: String,
    /// 修改时间，没有记录时写「未记录」。
    pub modified: String,
    /// 资源库扩展的一行摘要（ASMR 的 RJ 号、作品名、收听状态这些），没有时为空。
    pub library: String,
    /// 资源库类型的字段和写成的字，列表模式按它画列。
    pub fields: Vec<(String, String)>,
    /// 缩略图盒；宽高比也在这里，自适应和瀑布流按它算卡片尺寸。
    pub preview: PreviewLook,
    /// 类型图标，标题前面画。
    pub type_icon: Icon,
    /// 收集进资源库的那一天（1970-01-01 起的天数），段落按它分段。
    pub collected: Option<i64>,
    /// 折在一起的一组：标题、说明和成员。
    pub group: Option<GroupFace>,
    /// 插件画的画面和给它的数据；没有时宿主自己画。
    pub tile: Option<TileFace>,
}

/// 由插件画的一张卡。
#[derive(Clone, Debug)]
pub(super) struct TileFace {
    pub ui: Arc<LoadedUi>,
    pub data: Arc<serde_json::Value>,
}

impl CardFace {
    /// 从文件行算出卡片的文字、元信息和缩略图。
    pub(super) fn of(row: &FileRow) -> Self {
        let directory = row.kind == "directory";
        let kind_label = if directory {
            "文件夹".to_string()
        } else {
            row.extension
                .clone()
                .filter(|ext| !ext.trim().is_empty())
                .unwrap_or_else(|| "文件".into())
        };
        let size = match (row.size_label.trim().is_empty(), directory) {
            (true, true) => "目录项".to_string(),
            (true, false) => "未知".to_string(),
            (false, _) => row.size_label.clone(),
        };
        Self {
            key: row.key().into(),
            kind: row.kind.as_str().into(),
            path: row.path.as_str().into(),
            name: row.name.clone(),
            title: row.display_title(),
            hardlink: hardlink_label(row.hardlink_state.as_deref()),
            kind_label,
            size,
            modified: super::super::files::local_time::format_or(&row.modified_at, "未记录"),
            library: String::new(),
            fields: Vec::new(),
            preview: PreviewLook::of(row),
            type_icon: entry_icon(row),
            collected: None,
            group: None,
            tile: None,
        }
    }

    /// 带上资源库扩展的摘要（文件夹不带）。
    pub(super) fn with_library(mut self, library: String) -> Self {
        if !self.directory() {
            self.library = library;
        }
        self
    }

    /// 带上资源库类型的字段（文件夹不带）。
    pub(super) fn with_fields(mut self, row: &FileRow, keys: &[String]) -> Self {
        if !self.directory() {
            self.fields = keys
                .iter()
                .filter_map(|key| Some((key.clone(), field_text(key, row.metadata.get(key)?))))
                .collect();
        }
        self
    }

    /// 列表里这一列写什么。
    pub(super) fn column_text(&self, column: &SortField) -> String {
        match column {
            SortField::Name => self.title.clone(),
            SortField::Extension => self.kind_label.clone(),
            SortField::SizeBytes => self.size.clone(),
            SortField::ModifiedAt => self.modified.clone(),
            SortField::Metadata(key) => self
                .fields
                .iter()
                .find(|(field, _)| field == key)
                .map(|(_, text)| text.clone())
                .unwrap_or_default(),
        }
    }

    fn directory(&self) -> bool {
        &*self.kind == "directory"
    }

    /// 排版用的宽高比。
    ///
    /// 只有文件卡片跟着缩略图变宽，而且要等缩略图解码出来才改成这张图的原始宽高（夹到 0.55–2.4）。
    /// 文件夹卡片封面再宽也保持 1。
    /// 文件在缩略图画出以前同样是 1，不用元数据里的宽高提前把卡片拉宽。
    pub(super) fn aspect(&self) -> f32 {
        if let Some(aspect) = self.tile_aspect() {
            aspect
        } else if self.directory() || self.preview.texture.is_none() {
            1.0
        } else {
            self.preview.aspect
        }
    }

    /// 布局用的宽高比：已知原始宽高就用，不等缩略图画出来，免得段落和版面在缩略图到达时整片重排。
    pub(super) fn ratio(&self) -> f32 {
        self.tile_aspect().unwrap_or(self.preview.aspect)
    }

    /// 插件给这种卡片声明的宽高比，夹到和缩略图一样的范围。
    fn tile_aspect(&self) -> Option<f32> {
        let aspect = self.tile.as_ref()?.ui.aspect?;
        Some(aspect.clamp(0.55, 2.4))
    }

    /// 带上插件画的画面。文件夹和折起来的一组由宿主画。
    pub(super) fn with_tile(
        mut self,
        row: &FileRow,
        uis: &PluginUis,
        chosen: &Preferences,
    ) -> Self {
        if self.group.is_none() && !self.directory() {
            self.tile = uis
                .tile(row.asset_kind.as_deref(), chosen)
                .map(|ui| TileFace {
                    ui: ui.clone(),
                    data: uis.asset(ui, row, None),
                });
        }
        self
    }

    /// 没有缩略图，也不会是等着解码的图片或视频：版面里画成一条。
    pub(super) fn pictureless(&self) -> bool {
        self.tile.is_none()
            && self.preview.slot.is_none()
            && [PHOTO, VIDEO]
                .iter()
                .all(|icon| icon.as_ptr() != self.type_icon.as_ptr())
    }

    /// 带上收集时间。
    pub(super) fn with_collected(mut self, collected: Option<i64>) -> Self {
        self.collected = collected;
        self
    }

    /// 网格类卡片标题下的小字行数：文件有硬链接状态时一行，有资源库摘要时再一行。
    pub(super) fn body_lines(&self) -> usize {
        usize::from(!self.directory() && !self.hardlink.is_empty())
            + usize::from(!self.library.is_empty())
    }
}

/// 卡片仓里的一张卡片：行算出的部分，加上选中和放置态。
#[derive(Clone, Debug)]
pub(super) struct CardView {
    pub face: Arc<CardFace>,
    pub selected: bool,
    pub drop_target: bool,
}

impl CardView {
    /// 和 `other` 画出来一样：行算出的部分是同一份，选中和放置态也一样。
    pub(super) fn same_as(&self, other: &CardView) -> bool {
        Arc::ptr_eq(&self.face, &other.face)
            && self.selected == other.selected
            && self.drop_target == other.drop_target
    }
}

/// 卡片仓：本目录的全部卡片，按条目键找到一张。
pub(super) type Cards = Store<Vec<CardView>>;
/// 卡片仓里的一张。
pub(super) type CardItem = Item<Cards, Arc<str>, CardView>;

/// 卡片仓的键。
pub(super) fn card_key(card: &CardView) -> Arc<str> {
    card.face.key.clone()
}

/// 卡片仓里条目键是 `key` 的那一张。
pub(super) fn card_item(cards: Cards, key: &Arc<str>) -> CardItem {
    cards.keyed(card_key as fn(&CardView) -> Arc<str>).at(key)
}

/// 行里的一格：条目键、类型、路径和外框尺寸。成员或尺寸变了的行整行重建，所以这些是常量。
#[derive(Clone, Debug)]
pub(super) struct CardCell {
    pub key: Arc<str>,
    pub kind: Arc<str>,
    pub path: Arc<str>,
    pub geometry: CardBox,
    /// 标题下的小字行数（硬链接状态）。
    pub lines: usize,
    /// 列表模式的列；别的展示方式没有。
    pub columns: Arc<[SortField]>,
    /// 在定高板子里的坐标；顺着排的卡片没有。
    pub at: Option<(f32, f32)>,
}

/// 缩略图宽高比：已知原始宽高时夹到 0.55–2.4，否则按正方形。
pub(super) fn aspect(width: u32, height: u32) -> f32 {
    super::super::thumbs::content_aspect(width, height)
}

/// 自适应卡片的缩略图高。
pub(super) const ADAPTIVE_PREVIEW: f32 = 120.0;

/// 自适应：宽 `clamp(118, 120·比例 + 两侧内边距, 300)`，缩略图高 120、宽 120·比例，居中。
pub(super) fn adaptive_box(ratio: f32, scale: f32) -> CardBox {
    let preview_height = ADAPTIVE_PREVIEW * scale;
    let preview_width = preview_height * ratio;
    let width = (preview_width + CARD_PAD * 2.0).clamp(118.0 * scale, 300.0 * scale);
    CardBox {
        width,
        height: 0.0,
        preview_width: preview_width.min(width - CARD_BORDER * 2.0),
        preview_height,
        look: None,
    }
}

/// 网格卡片的宽度。
const GRID_WIDTH: f32 = 148.0;

/// 网格：卡片 148×190，缩略图撑满内容宽（卡宽减两侧边框和内边距）、高 112。
pub(super) const GRID_BOX: CardBox = CardBox {
    width: GRID_WIDTH,
    height: 190.0,
    preview_width: GRID_WIDTH - (CARD_BORDER + CARD_PAD) * 2.0,
    preview_height: 112.0,
    look: None,
};

/// 按缩略图大小放缩的网格卡片：图跟着放缩，标题区不变。
pub(super) fn grid_box(scale: f32) -> CardBox {
    let width = GRID_BOX.width * scale;
    let preview_height = GRID_BOX.preview_height * scale;
    CardBox {
        width,
        height: GRID_BOX.height - GRID_BOX.preview_height + preview_height,
        preview_width: width - (CARD_BORDER + CARD_PAD) * 2.0,
        preview_height,
        look: None,
    }
}

/// 列表：撑满一行，至少 72 高。
pub(super) const LIST_BOX: CardBox = CardBox {
    width: 0.0,
    height: 0.0,
    preview_width: 56.0,
    preview_height: 56.0,
    look: None,
};

/// 条目卡片。单击选中、连点进入或预览、右键打开菜单都挂在卡片上；处理器只带条目路径这个常量。
/// 菜单键和 Shift+F10 也打开菜单（锚在卡片中心），焦点落在首项。
pub(super) fn card(cell: &CardCell, mode: DisplayMode, cards: Cards) -> AnyView {
    let item = card_item(cards, &cell.key);
    let current = untrack(|| item.try_with(CardView::clone)).unwrap_or_else(|| {
        eprintln!("Nana 文件卡片在卡片仓里找不到：{}", cell.key);
        placeholder(cell)
    });
    let list = mode.is_list();
    let geometry = cell.geometry;
    let content = if let Some(look) = geometry.look {
        tiles::content(cell, look, item, &current)
    } else if list {
        list_content(cell, item, &current)
    } else {
        tile_content(cell, mode, item, &current)
    };
    let path = cell.path.to_string();
    let menu_path = cell.path.to_string();
    let card_ref = node_ref();
    register_entry(
        card_ref,
        EntryNode {
            kind: EntryKind::Card {
                directory: &*cell.kind == "directory",
            },
            path: path.clone(),
        },
    );
    let drag = drag_handler(path.clone(), card_ref);
    let entry = ListItem::new(current.face.name.clone())
        .selected(current.selected)
        .style(card_style(mode, geometry, current.drop_target));
    let entry = widget(entry)
        .prop::<String, fields::list_item::label>(move || {
            item.try_with(|card| card.face.name.clone())
                .unwrap_or_default()
        })
        .prop::<bool, fields::list_item::selected>(move || {
            item.try_with(|card| card.selected).unwrap_or(false)
        })
        .prop::<NodeStyle, StyleField>(move || {
            card_style(
                mode,
                geometry,
                item.try_with(|card| card.drop_target).unwrap_or(false),
            )
        })
        .content(content)
        .key(view_key("file-row", &cell.key))
        .node_ref(card_ref)
        .on_cx(move |_, _: &Activate, cx| {
            cx.dispatch_program_all(file_message(super::grid::row_activation(&path)));
        })
        .on_cx(drag)
        .on_cx(|_, event: &nana_ui::runtime::FileDropEvent, cx| {
            cx.dispatch_program_all(file_message(FilesMessage::HostDrop(event.clone())));
        })
        .on_cx(move |_, event: &SecondaryPress, cx| {
            cx.dispatch_program_all(file_message(FilesMessage::OpenEntryMenu {
                path: menu_path.clone(),
                x: event.x,
                y: event.y,
            }));
        })
        .into_any();
    let mut frame = Stack::column(0.0)
        .grow(0.0)
        .shrink(0.0)
        .min_width(LengthSpec::Px(0.0));
    frame = if geometry.width > 0.0 {
        frame.width(LengthSpec::Px(geometry.width))
    } else {
        frame.width(LengthSpec::Fill)
    };
    if let Some((x, y)) = cell.at {
        frame = frame.with_layout(move |layout| {
            layout.position = nana_ui_core::PositionSpec::Absolute;
            layout.offset_left = Some(LengthSpec::Px(x));
            layout.offset_top = Some(LengthSpec::Px(y));
        });
    } else if !list && mode != DisplayMode::Masonry {
        frame = frame.with_layout(|layout| layout.align_self = Some(AlignSpec::Start));
    }
    widget(frame).children((entry,)).into_any()
}

/// 卡片上的拖动：每个采样带着条目路径和卡片节点交给输入归约。
///
/// NanaUI 越过 4px 就算拖动，松手不再激活卡片；条目拖动要走过 [`ENTRY_DRAG_PX`] 才起步。
/// 一直没走那么远就松手，仍按一次单击处理。
fn drag_handler(
    path: String,
    card: NodeRef,
) -> impl FnMut(&mut ListItem, &PointerDragged, &mut nana_ui::runtime::ViewContext<'_, ListItem>)
+ Send
+ 'static {
    let mut farthest = 0.0_f32;
    move |_, event, cx| {
        if event.phase == PointerDragPhase::Started {
            farthest = 0.0;
        }
        farthest = farthest.max(event.dx.hypot(event.dy));
        cx.dispatch_program_all(ShellMessage::Input(InputMessage::PointerDrag(DragSample {
            row: Some(path.clone()),
            anchor: card.get_untracked(),
            phase: event.phase,
            x: event.x,
            y: event.y,
            dx: event.dx,
            dy: event.dy,
            append: event.modifiers.control || event.modifiers.meta,
        })));
        if event.phase == PointerDragPhase::Ended && farthest < ENTRY_DRAG_PX {
            cx.dispatch_program_all(file_message(super::grid::row_activation(&path)));
        }
    }
}

/// 卡片仓里没有这一张时（不该发生）画的空卡片：只有键、类型和路径。
fn placeholder(cell: &CardCell) -> CardView {
    let face = CardFace {
        key: cell.key.clone(),
        kind: cell.kind.clone(),
        path: cell.path.clone(),
        name: String::new(),
        title: String::new(),
        hardlink: "",
        kind_label: String::new(),
        size: String::new(),
        modified: String::new(),
        library: String::new(),
        fields: Vec::new(),
        preview: PreviewLook::default(),
        type_icon: FILE,
        collected: None,
        group: None,
        tile: None,
    };
    CardView {
        face: Arc::new(face),
        selected: false,
        drop_target: false,
    }
}

/// 卡片底、边和内边距。选中和放置态用主题混色，不写死 RGB。
fn card_style(mode: DisplayMode, geometry: CardBox, drop_target: bool) -> NodeStyle {
    if let Some(look) = geometry.look {
        return tiles::frame_style(look, geometry.height, drop_target);
    }
    let list = mode.is_list();
    let mut style = NodeStyle::default();
    style.set_background(Some(SemanticColorRole::Background));
    style.set_radius(Some(RadiusTier::Lg));
    style.painter = Some(
        crate::shell::focus_ring::ItemFocusRing {
            radius: RadiusTier::Lg,
        }
        .into(),
    );
    style.set_foreground(Some(SemanticColorRole::Text));
    let selected = SemanticPaint {
        background_mix: Some(SemanticColorMix::new(
            SemanticColorRole::Background,
            SemanticColorRole::Accent,
            0.9,
        )),
        border_mix: Some(SemanticColorMix::new(
            SemanticColorRole::Accent,
            SemanticColorRole::BorderStrong,
            0.34,
        )),
        ..SemanticPaint::default()
    };
    style.interaction.hovered = SemanticPaint {
        background: Some(SemanticColorRole::Hover),
        ..SemanticPaint::default()
    };
    style.interaction.pressed = style.interaction.hovered;
    style.interaction.selected = selected;
    style.interaction.selected_hovered = selected;
    style.interaction.selected_pressed = selected;
    if drop_target {
        style.interaction.base = SemanticPaint {
            background_mix: Some(SemanticColorMix::new(
                SemanticColorRole::Accent,
                SemanticColorRole::Active,
                0.14,
            )),
            border_mix: Some(SemanticColorMix::alpha(SemanticColorRole::Accent, 0.45)),
            ..SemanticPaint::default()
        };
        style.interaction.hovered = style.interaction.base;
    }
    let layout = Arc::make_mut(&mut style.layout);
    layout.direction = Some(nana_ui_core::FlexDirection::Column);
    tiers::border(layout, 1);
    layout.width = Some(LengthSpec::Fill);
    layout.min_width = Some(LengthSpec::Px(0.0));
    layout.align_items = AlignSpec::Stretch;
    let padding_x = if list {
        columns::ROW_PAD_STEP
    } else {
        CARD_PAD_STEP
    };
    tiers::padding_xy(layout, padding_x, CARD_PAD_STEP);
    if geometry.height > 0.0 {
        layout.height = Some(LengthSpec::Px(geometry.height));
    }
    if list {
        layout.min_height = Some(LengthSpec::Px(LIST_MIN_HEIGHT));
    }
    style
}

/// 网格、自适应和瀑布流：缩略图在上，标题居中在下；文件有硬链接状态时标题下多一行。
fn tile_content(cell: &CardCell, mode: DisplayMode, item: CardItem, current: &CardView) -> AnyView {
    let face = &current.face;
    let geometry = cell.geometry;
    let mut lines = vec![
        widget(title(face.title.clone(), false))
            .prop::<String, fields::text::value>(move || {
                item.try_with(|card| card.face.title.clone())
                    .unwrap_or_default()
            })
            .key(view_key("file-title", &cell.key))
            .into_any(),
    ];
    if !mode.is_list() && !face.directory() {
        lines.push(
            widget(style::centered(
                style::small_muted(face.hardlink).truncating(),
            ))
            .prop::<String, HiddenWhenEmpty<fields::text::value>>(move || {
                item.try_with(|card| card.face.hardlink.to_string())
                    .unwrap_or_default()
            })
            .key(format!("{}-0", view_key("file-line", &cell.key)))
            .into_any(),
        );
        lines.push(
            widget(style::centered(library_text(face.library.clone())))
                .prop::<String, HiddenWhenEmpty<fields::text::value>>(move || {
                    item.try_with(|card| card.face.library.clone())
                        .unwrap_or_default()
                })
                .key(format!("{}-library", view_key("file-line", &cell.key)))
                .into_any(),
        );
    }
    let body = widget(
        style::column(LINE_GAP_STEP)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0))
            .justify(JustifySpec::Center),
    )
    .children(lines)
    .into_any();
    // 网格卡片定高 190，内容比它矮，竖直居中。
    let mut column = style::column(TILE_GAP_STEP)
        .align(AlignSpec::Center)
        .width(LengthSpec::Fill)
        .min_width(LengthSpec::Px(0.0));
    if geometry.height > 0.0 {
        column = column.height(LengthSpec::Fill).justify(JustifySpec::Center);
    }
    let look = move || {
        item.try_with(|card| card.face.preview.clone())
            .unwrap_or_default()
    };
    let preview = plugin_tile(cell, item, current).unwrap_or_else(|| {
        preview_box(
            look,
            Some(geometry.preview_width),
            geometry.preview_height,
            24.0,
            RadiusTier::Md,
            &cell.key,
        )
    });
    widget(column).children((preview, body)).into_any()
}

/// 插件画的画面，占缩略图那一块。不归插件画、或者数据超出上限时没有。
fn plugin_tile(cell: &CardCell, item: CardItem, current: &CardView) -> Option<AnyView> {
    let face = current.face.tile.clone()?;
    let latest = face.data;
    plugin_ui::tile(
        &face.ui,
        move || {
            item.try_with(|card| card.face.tile.as_ref().map(|tile| tile.data.clone()))
                .flatten()
                .unwrap_or_else(|| latest.clone())
        },
        cell.geometry.preview_width,
        cell.geometry.preview_height,
        view_key("file-tile", &cell.key),
    )
}

/// 列表：56 方缩略图、标题和路径，后面是对齐的列（见 `files_view/columns.rs`）。
///
/// 标题下面一行依次是资源库摘要、路径和硬链接状态，放不下时摘要和路径各自截断。
fn list_content(cell: &CardCell, item: CardItem, current: &CardView) -> AnyView {
    let face = &current.face;
    let geometry = cell.geometry;
    let library = widget(shrinking(library_text(face.library.clone())))
        .prop::<String, HiddenWhenEmpty<fields::text::value>>(move || {
            item.try_with(|card| card.face.library.clone())
                .unwrap_or_default()
        })
        .key(view_key("file-library", &cell.key));
    let path = widget(shrinking(
        style::small_muted(cell.path.to_string()).truncating(),
    ))
    .key(view_key("file-path", &cell.key));
    let hardlink = widget(style::small_muted(face.hardlink).nowrap(true))
        .prop::<String, HiddenWhenEmpty<fields::text::value>>(move || {
            item.try_with(|card| card.face.hardlink.to_string())
                .unwrap_or_default()
        })
        .key(view_key("file-hardlink", &cell.key));
    let body = widget(columns::title_column())
        .children((
            widget(title(face.title.clone(), true))
                .prop::<String, fields::text::value>(move || {
                    item.try_with(|card| card.face.title.clone())
                        .unwrap_or_default()
                })
                .key(view_key("file-title", &cell.key)),
            widget(
                style::row(SpacingStep::Md)
                    .width(LengthSpec::Fill)
                    .min_width(LengthSpec::Px(0.0)),
            )
            .children((library, path, hardlink)),
        ))
        .into_any();
    let look = move || {
        item.try_with(|card| card.face.preview.clone())
            .unwrap_or_default()
    };
    let preview = preview_box(
        look,
        Some(geometry.preview_width),
        geometry.preview_height,
        24.0,
        RadiusTier::Sm,
        &cell.key,
    );
    let mut content = vec![preview, body];
    content.extend(columns::cells(
        &cell.columns,
        item,
        face,
        &view_key("file-meta", &cell.key),
    ));
    widget(
        style::row(columns::COLUMN_GAP_STEP)
            .align(AlignSpec::Center)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0)),
    )
    .children(content)
    .into_any()
}

/// 一行里可以缩到 0 的字，放不下时用省略号截断。
fn shrinking(mut text: Text) -> Text {
    let layout = Arc::make_mut(&mut text.style.layout);
    layout.min_width = Some(LengthSpec::Px(0.0));
    layout.flex_shrink = Some(1.0);
    text
}

/// 资源库摘要：12px 强调色，一行放不下用省略号截断。
fn library_text(text: String) -> Text {
    style::text(
        text,
        12.0,
        TextWeight::Regular,
        SemanticColorRole::Accent,
        12.0 * style::LINE_BODY,
    )
    .truncating()
}

/// 卡片标题：14px/700，去掉扩展名，最多两行，网格里居中并至少占两行高。
fn title(label: String, list: bool) -> Text {
    let mut node = style::text(
        label,
        14.0,
        TextWeight::Bold,
        SemanticColorRole::Text,
        14.0 * TITLE_LEADING,
    );
    {
        let layout = Arc::make_mut(&mut node.style.layout);
        layout.text_ext.line_clamp = Some(2);
        layout.text_overflow_ellipsis = true;
        layout.width = Some(LengthSpec::Fill);
        layout.min_width = Some(LengthSpec::Px(0.0));
        layout.text_ext.overflow_wrap = Some(nana_ui_core::OverflowWrapSpec::Anywhere);
        if !list {
            layout.min_height = Some(LengthSpec::Px(TITLE_MIN_HEIGHT));
        }
    }
    if list { node } else { style::centered(node) }
}

/// 缩略图盒：已有纹理用 cover 铺满；只有像素时自绘 cover；都没有时按类型画白色图标。
///
/// 盒子的自绘和纹理节点都绑在 `look` 上：缩略图到达时只换这两样，盒子不重建。没有纹理时纹理节点
/// 藏着、不占布局。`width` 为空时撑满所在列宽（详情卡片用）。
pub(super) fn preview_box<F>(
    look: F,
    width: Option<f32>,
    height: f32,
    icon_size: f32,
    radius: RadiusTier,
    key: &str,
) -> AnyView
where
    F: Fn() -> PreviewLook + Clone + Send + 'static,
{
    let current = untrack(&look);
    let frame_look = look.clone();
    let thumb_look = look.clone();
    let resource_look = look.clone();
    let mut thumb = Thumbnail::new(current.resource())
        .fit(ContentFit::Cover)
        .aspect(current.aspect);
    {
        let layout = Arc::make_mut(&mut thumb.style.layout);
        layout.width = Some(width.map_or(LengthSpec::Fill, LengthSpec::Px));
        layout.height = Some(LengthSpec::Px(height));
        thumb.style.set_radius(Some(radius));
    }
    let thumb = widget(thumb)
        .visible(move || thumb_look().texture.is_some())
        .prop::<TextureSlotName, fields::thumbnail::resource>(move || resource_look().resource())
        .prop::<f32, fields::thumbnail::aspect>(move || look().aspect);
    let frame = Stack::column(0.0).style(preview_frame_style(
        &current, width, height, icon_size, radius,
    ));
    widget(frame)
        .prop::<NodeStyle, StyleField>(move || {
            preview_frame_style(&frame_look(), width, height, icon_size, radius)
        })
        .children((thumb,))
        .key(format!("file-preview-{}", style::key_part(key)))
        .into_any()
}

/// 缩略图盒的样式：固定宽高（或撑满列宽）、底色和图标的自绘、裁掉溢出。
fn preview_frame_style(
    look: &PreviewLook,
    width: Option<f32>,
    height: f32,
    icon_size: f32,
    radius: RadiusTier,
) -> NodeStyle {
    let painter = PreviewPainter {
        tone: look.tone,
        icon: look.icon,
        icon_size,
        radius,
    };
    let frame = match width {
        Some(width) => style::fixed(Stack::column(0.0), width, height),
        None => Stack::column(0.0)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0))
            .height(LengthSpec::Px(height))
            .min_height(LengthSpec::Px(height)),
    };
    frame
        .painter(painter)
        .with_layout(|layout| {
            layout.overflow_x = nana_ui_core::OverflowSpec::Hidden;
            layout.overflow_y = nana_ui_core::OverflowSpec::Hidden;
        })
        .node_style()
}

/// 类型图标：先看素材类型，没有时按扩展名；认不出的画文件图标。
pub(super) fn entry_icon(row: &FileRow) -> Icon {
    if row.kind == "directory" {
        return FOLDER;
    }
    let extension = row
        .extension
        .as_deref()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    match (row.asset_kind.as_deref(), extension.as_str()) {
        (Some("image"), _) => PHOTO,
        (Some("video"), _) | (_, "mp4" | "mov" | "mkv" | "webm" | "avi" | "m4v") => VIDEO,
        (Some("audio"), _) | (_, "mp3" | "wav" | "ogg" | "flac" | "m4a" | "aac" | "opus") => {
            FILE_MUSIC
        }
        _ => match super::super::inspect::support::classify(&extension) {
            super::super::inspect::PreviewKind::Image => PHOTO,
            _ => FILE,
        },
    }
}

/// 组装键不能带路径分隔符。`notes/page.pdf` 里的 `/` 会让整行挂载失败。
pub(super) fn view_key(prefix: &str, key: &str) -> String {
    format!("{prefix}-{}", style::key_part(key))
}
