//! 选中了东西以后，列表右边的详情。没有选中时不出现，列表占满整个宽。
//!
//! 选了一项：图（右上角叠着打开、定位和更多，见 `detail/hero.rs`）、名字、所在文件夹，下面的星级、备注和标签
//! 直接在上面改，再是一条颜色带、尺寸大小格式一行、修改时间一行、链接，最后是能补上的信息。
//! 选了几项：前三张叠成一摞、「选了 3 项」、共有的标签和在哪几个合集里，再是一列动作（`detail/actions.rs`）。
//! 选中的正好是折起来的一组时写这一组（`detail/group.rs`）。详情直接铺在主区白底上，自己纵向滚动。
//!
//! 回收站的删除时间：素材 id 对得上时，把已经读回的详情元数据叠到列表条目上（同键以详情为准）。
//! 类型、大小、硬链接和修改时间只读列表条目。编辑器的星级、备注、链接和标签读同一份叠层。
//!
//! 常驻：外框只建一次，宽度按投影绑定。里面按「显示什么」（[`DetailKey`]）换一整块：
//! 换了选中项、选中数或卡片种类时回到顶部；同一项里的文字、缩略图和可有可无的行按字段绑定，
//! 元数据编辑区常驻，输入框不因为别的更新重建。

use std::collections::{BTreeMap, HashSet};

use nana_ui::runtime::view::fields::{self, HiddenWhenEmpty};
use nana_ui::runtime::view::{AnyView, IntoView, Signal, dynamic, signal, untrack, widget};
use nana_ui::runtime::{
    LengthSpec, NodeStyle, OverflowSpec, ScrollAxes, ScrollView, SemanticColorRole, Stack,
};

use super::super::ShellViewModel;
use super::super::archive_page::{self, VolumeSignals, take_section, volume_list};
use super::super::completion;
use super::super::files::source_edit;
use super::super::files::{FileContext, FileRow, hardlink_label, local_time};
use super::super::inspect_library::format_original_size;
use super::super::inspect_metadata_view::{
    self, MetadataSignals, metadata_link, metadata_more, metadata_words,
};
use super::super::inspect_view::swatch_strip;
use super::super::plugin_ui::{self, PluginBlock, plugin_block_list, plugin_blocks_for};
use super::batch::{BatchSignals, batch_panel, batch_words};
use super::bind::{StyleField, fill_container};
use super::cards::PreviewLook;
use super::group_detail::{self, GroupDetailView};
use super::in_collections::{self, HeldSignals};
use super::lookup::{LookupSignals, lookup_panel};
use super::open_line::{OpenLineSignals, open_line};
use super::source_edit::{SourceSignals, panel as source_panel};
use super::style;
use super::take_card::{TakeCardSignals, export_card};
use crate::theme_map::tiers;
use nana_ui_core::{SpacingStep, TextWeight};

mod actions;
mod group;
mod hero;

use actions::{ActionSignals, action_list};
use hero::HeroTarget;

/// 详情里现在显示哪一种卡片。和滚动区的键一起决定要不要换一整块。
#[derive(Clone, Debug, PartialEq)]
enum DetailKind {
    /// 选中了不止一项。
    Multi,
    /// 正在改选中几项的来源，数是哪一次编辑。
    Source(u64),
    /// 折在一张卡片里的一组。
    Group(String),
    /// 单个条目。文件（不在回收站里）才接元数据编辑，回收站多一行删除时间。
    Entry {
        key: String,
        metadata: bool,
        trash: bool,
    },
    /// 打开着的压缩包自己：不画图，它的内容就在左边。套着的包没有素材可改。
    Pack { key: String },
    /// 封面视图里选中的一组。
    LibraryGroup,
    /// 封面视图里选中的几组。
    LibraryGroups,
    /// 没有选择，或者预览页打开着：详情不建，元数据编辑区只在预览页里有一份。
    Idle,
}

/// 详情的整块身份：卡片种类，加上滚动区的键（按显示的条目取）。
#[derive(Clone, Debug, PartialEq)]
struct DetailKey {
    kind: DetailKind,
    scroll: String,
}

/// 单个条目的文字。空字符串的行不占位。
#[derive(Clone, Debug, Default, PartialEq)]
struct EntryView {
    title: String,
    /// 所在的文件夹，在根目录里时为空。
    subline: String,
    /// 「1600 × 2000，2.3 MB，PNG」。
    facts: String,
    /// 「2026/10/8 12:00 修改」，回收站里后面再写什么时候删的。
    dates: String,
    hardlink: String,
    /// 受保护文件夹的提示。
    protected: String,
    /// 色板颜色，原样保留：建色块时跳过不合法的，一个合法的都没有时整条不占位。
    palette: Vec<String>,
}

/// 几项或一组的标题和下面一行小字。
#[derive(Clone, Debug, Default, PartialEq)]
struct SummaryView {
    title: String,
    subline: String,
}

/// 现在画着哪几块插件界面：预览页开着时是它右列的，否则是文件详情里的。
pub(in crate::shell) fn plugin_blocks(model: &ShellViewModel) -> Vec<plugin_ui::Target> {
    let blocks = if super::previewing(model) {
        inspect_metadata_view::viewed_blocks(model)
    } else {
        Projection::of(model).blocks
    };
    blocks.iter().map(PluginBlock::target).collect()
}

/// 外框的宽度排法。
#[derive(Clone, Copy, Debug, PartialEq)]
struct FrameLook {
    /// 窄窗口里详情排到文件卡片下面，整行宽。
    stacked: bool,
    /// 没有选择，或者用户收起了详情，不占位。
    hidden: bool,
}

/// 详情的常驻信号。元数据编辑区的信号在 [`MetadataSignals`]，和预览页共用。
#[derive(Clone, Copy)]
pub(super) struct DetailSignals {
    frame: Signal<FrameLook>,
    key: Signal<DetailKey>,
    entry: Signal<EntryView>,
    preview: Signal<PreviewLook>,
    hero: Signal<HeroTarget>,
    stack: Signal<Vec<PreviewLook>>,
    actions: ActionSignals,
    summary: Signal<SummaryView>,
    title: group::TitleSignals,
    members: Signal<Vec<group::Member>>,
    blocks: Signal<Vec<PluginBlock>>,
    library_group: Signal<GroupDetailView>,
    batch: BatchSignals,
    held: HeldSignals,
    source: SourceSignals,
    lookup: LookupSignals,
    open_line: OpenLineSignals,
    export: TakeCardSignals,
    volumes: VolumeSignals,
}

impl DetailSignals {
    /// 在常驻作用域里建信号，初值是这一刻的投影。
    pub(super) fn new(model: &ShellViewModel) -> Self {
        let projected = Projection::of(model);
        Self {
            frame: signal(projected.frame),
            key: signal(projected.key),
            entry: signal(projected.entry),
            preview: signal(projected.preview),
            hero: signal(projected.hero),
            stack: signal(projected.stack),
            actions: ActionSignals::new(model),
            summary: signal(projected.summary),
            title: group::TitleSignals::new(model),
            members: signal(projected.members),
            blocks: signal(projected.blocks),
            library_group: group_detail::view_signal(model),
            batch: BatchSignals::new(model),
            held: HeldSignals::new(model),
            source: SourceSignals::new(model),
            lookup: LookupSignals::new(model),
            open_line: OpenLineSignals::new(model),
            export: TakeCardSignals::new(model),
            volumes: VolumeSignals::new(model),
        }
    }

    /// 写入投影，只写变了的。
    pub(super) fn write(&self, model: &ShellViewModel) {
        let projected = Projection::of(model);
        self.frame.try_set_if_changed(projected.frame);
        self.entry.try_set_if_changed(projected.entry);
        self.preview.try_set_if_changed(projected.preview);
        self.hero.try_set_if_changed(projected.hero);
        self.stack.try_set_if_changed(projected.stack);
        self.actions.write(model);
        self.summary.try_set_if_changed(projected.summary);
        self.title.write(model);
        self.members.try_set_if_changed(projected.members);
        self.blocks.try_set_if_changed(projected.blocks);
        if let Some(group) = projected.library_group {
            self.library_group.try_set_if_changed(group);
        }
        self.batch.write(model);
        self.held.write(model);
        self.source.write(model);
        self.lookup.write(model);
        self.open_line.write(model);
        self.export.write(model);
        self.volumes.write(model);
        self.key.try_set_if_changed(projected.key);
    }
}

/// 详情的全部投影。只投影显示的那一种卡片，其余保持默认值。
struct Projection {
    frame: FrameLook,
    key: DetailKey,
    entry: EntryView,
    preview: PreviewLook,
    hero: HeroTarget,
    stack: Vec<PreviewLook>,
    summary: SummaryView,
    members: Vec<group::Member>,
    blocks: Vec<PluginBlock>,
    library_group: Option<GroupDetailView>,
}

impl Projection {
    fn of(model: &ShellViewModel) -> Self {
        let ctx = FileContext::from_model(model);
        let files = &model.files;
        let rows = files.listed_rows(&ctx);
        let selected = files.selected.iter().collect::<HashSet<_>>();
        let chosen = rows
            .iter()
            .copied()
            .filter(|row| {
                selected.contains(&row.path) || files.primary.as_deref() == Some(row.path.as_str())
            })
            .collect::<Vec<_>>();
        let frame = FrameLook {
            stacked: model.viewport_width <= super::STACKED_VIEWPORT_PX,
            hidden: true,
        };
        let mut projected = Self {
            frame,
            key: DetailKey {
                kind: DetailKind::Idle,
                scroll: String::new(),
            },
            entry: EntryView::default(),
            preview: PreviewLook::default(),
            hero: HeroTarget::default(),
            stack: Vec::new(),
            summary: SummaryView::default(),
            members: Vec::new(),
            blocks: Vec::new(),
            library_group: None,
        };
        if super::previewing(model) {
            return projected;
        }
        projected.fill(model, &ctx, &rows, &chosen);
        projected.frame.hidden = files.detail_hidden || projected.key.kind == DetailKind::Idle;
        projected
    }

    /// 照现在选中的内容写详情。没有选中时什么都不写。
    fn fill(
        &mut self,
        model: &ShellViewModel,
        ctx: &FileContext,
        rows: &[&FileRow],
        chosen: &[&FileRow],
    ) {
        let files = &model.files;
        if let Some(card) = group::chosen_group(files, chosen)
            && let Some((summary, preview, members)) = group::project(&card)
        {
            let key = card.lead.key();
            self.summary = summary;
            self.preview = preview;
            self.members = members;
            self.key = DetailKey {
                scroll: format!("group-{key}"),
                kind: DetailKind::Group(key),
            };
            return;
        }
        if chosen.len() > 1 {
            let bytes = chosen
                .iter()
                .map(|row| row.size_bytes.max(0) as u64)
                .sum::<u64>();
            self.summary = SummaryView {
                title: format!("选了 {} 项", chosen.len()),
                // 回收站里的拖不出去，不说后半句。
                subline: [
                    (bytes > 0).then(|| format!("共 {}", format_original_size(Some(bytes as f64)))),
                    (!ctx.trash).then(|| "直接拖到别的软件里也行".to_string()),
                ]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join("，"),
            };
            self.stack = chosen
                .iter()
                .take(hero::STACKED)
                .map(|row| PreviewLook::of(row))
                .collect();
            self.key = match source_edit::current(model) {
                Some(edit) => DetailKey {
                    kind: DetailKind::Source(edit.id),
                    scroll: format!("source-{}", edit.id),
                },
                None => DetailKey {
                    kind: DetailKind::Multi,
                    scroll: format!("multi-{}", chosen.len()),
                },
            };
            return;
        }
        let current = files
            .primary
            .as_ref()
            .and_then(|primary| rows.iter().copied().find(|row| &row.path == primary))
            .or_else(|| chosen.first().copied());
        if let Some(row) = current {
            let metadata = row.kind != "directory" && !ctx.trash;
            self.entry = entry_view(model, ctx, row);
            self.preview = PreviewLook::of(row);
            self.hero = hero_target(model, ctx, row);
            self.blocks = plugin_blocks_for(model, row);
            self.key = DetailKey {
                kind: DetailKind::Entry {
                    key: row.key(),
                    metadata,
                    trash: ctx.trash,
                },
                scroll: format!("entry-{}", row.key()),
            };
            return;
        }
        if let Some(row) = archive_page::inside(model).and(archive_page::pack_row(model)) {
            self.entry = entry_view(model, ctx, row);
            self.hero = hero_target(model, ctx, row);
            self.blocks = plugin_blocks_for(model, row);
            self.key = DetailKey {
                kind: DetailKind::Pack { key: row.key() },
                scroll: format!("pack-{}", row.key()),
            };
            return;
        }
        let chosen = model.library_views.chosen_groups();
        if let Some(groups) = chosen.filter(|groups| groups.group_ids.len() > 1) {
            self.summary = SummaryView {
                title: format!("选了 {}", model.library_views.name_of(groups)),
                subline: model.library_views.summary_of(groups).map_or_else(
                    String::new,
                    |summary| {
                        let bytes = format_original_size(Some(summary.bytes as f64));
                        format!("共 {} 个文件，{bytes}", summary.files)
                    },
                ),
            };
            self.stack = super::groups::chosen_covers(model, hero::STACKED);
            self.key = DetailKey {
                kind: DetailKind::LibraryGroups,
                scroll: format!("library-groups-{}", groups.group_ids.len()),
            };
            return;
        }
        if let Some(group) = GroupDetailView::of(model) {
            self.key = DetailKey {
                kind: DetailKind::LibraryGroup,
                scroll: format!("library-group-{}", group.id()),
            };
            self.library_group = Some(group);
            return;
        }
    }
}

/// 现在有没有详情要显示。列表按它估自己的宽。
pub(super) fn shown(model: &ShellViewModel) -> bool {
    !Projection::of(model).frame.hidden
}

/// 图上的按钮对着谁。回收站里的不能打开，也不在原来的位置上。
fn hero_target(model: &ShellViewModel, ctx: &FileContext, row: &FileRow) -> HeroTarget {
    HeroTarget {
        path: row.path.clone(),
        open: (!ctx.trash).then_some(if row.kind == "directory" {
            "进入文件夹"
        } else {
            "打开预览"
        }),
        reveal: (!ctx.trash)
            .then(|| super::super::input::resolve_entry_absolute(model, &row.path))
            .filter(|path| !path.is_empty()),
    }
}

/// 单个条目的名字、位置、两行事实和颜色。
///
/// 尺寸和删除时间把对得上的素材详情叠到列表元数据上。类型、大小、硬链接和修改时间只读这一行。
fn entry_view(model: &ShellViewModel, ctx: &FileContext, row: &FileRow) -> EntryView {
    let overlay = model.files.detail_metadata(row.asset_id.as_deref());
    let metadata_palette = if !row.palette.is_empty() {
        row.palette.clone()
    } else if model.inspect.target_path.as_deref() == Some(row.path.as_str()) {
        model.inspect.palette.clone()
    } else {
        Vec::new()
    };
    let palette = super::super::palette::swatch_colors(
        &metadata_palette,
        row.thumbnail_path.as_deref(),
        &model.files,
    );
    let number = |key: &str| {
        let value = overlay
            .and_then(|map| map.get(key))
            .or(row.metadata.get(key))?;
        value.as_f64().filter(|value| *value > 0.0)
    };
    let size = number("width")
        .zip(number("height"))
        .map(|(width, height)| format!("{width:.0} × {height:.0}"));
    let facts = [
        size.unwrap_or_default(),
        row.size_label.trim().to_string(),
        type_label(row),
    ]
    .into_iter()
    .filter(|text| !text.is_empty())
    .collect::<Vec<_>>()
    .join("，");
    let mut dates = local_time::format_or(&row.modified_at, "");
    if !dates.is_empty() {
        dates.push_str(" 修改");
    }
    if ctx.trash {
        let deleted =
            local_time::format_or(&overlaid_text(&row.metadata, overlay, "deletedAt"), "");
        if !deleted.is_empty() {
            dates = format!("{dates}，{deleted} 删除");
        }
    }
    EntryView {
        title: row.display_title(),
        subline: archive_page::whereabouts(&row.path).unwrap_or_else(|| {
            let parent = row.path.rsplit_once('/');
            parent.map_or_else(String::new, |(parent, _)| parent.replace('/', " / "))
        }),
        facts,
        dates,
        hardlink: hardlink_label(row.hardlink_state.as_deref()).to_string(),
        protected: row.protected_tip.clone(),
        palette,
    }
}

/// 元数据文字：详情里有这个键就用详情的，不是字符串当成空；详情没有这个键才用列表上的。
fn overlaid_text(
    row: &BTreeMap<String, serde_json::Value>,
    overlay: Option<&BTreeMap<String, serde_json::Value>>,
    key: &str,
) -> String {
    if let Some(overlay) = overlay {
        if let Some(value) = overlay.get(key) {
            return value.as_str().unwrap_or("").to_string();
        }
    }
    row.get(key)
        .and_then(|value| value.as_str())
        .unwrap_or("")
        .to_string()
}

/// 详情卡片。窄窗口里是排在文件卡片下面的整行版式。
pub(super) fn detail_aside(signals: DetailSignals, metadata: MetadataSignals) -> AnyView {
    let frame = signals.frame;
    let initial = frame.get_untracked();
    let body = dynamic(signals.key, move |key: &DetailKey| {
        scroller(key, signals, metadata)
    })
    .css(fill_container());
    widget(Stack::column(0.0).style(frame_style(initial)))
        .prop::<NodeStyle, StyleField>(move || frame_style(frame.get()))
        .visible(move || frame.with(|look| !look.hidden))
        .children((body,))
        .key("file-detail")
        .into_any()
}

/// 外框：没有底色，裁掉溢出；宽排版定宽 300，窄排版铺满。
fn frame_style(look: FrameLook) -> NodeStyle {
    let frame = Stack::fill_column(0.0)
        .min_height(LengthSpec::Px(0.0))
        .with_layout(|layout| {
            layout.overflow_x = OverflowSpec::Hidden;
            layout.overflow_y = OverflowSpec::Hidden;
        });
    let frame = if look.stacked {
        frame.min_width(LengthSpec::Px(0.0))
    } else {
        let width = super::DETAIL_WIDTH;
        frame
            .width(LengthSpec::Px(width))
            .min_width(LengthSpec::Px(width))
            .grow(0.0)
            .shrink(0.0)
    };
    frame.node_style()
}

/// 滚动区和里面的内容。滚动区按显示的条目取键：换选中项回到顶部。
fn scroller(key: &DetailKey, signals: DetailSignals, metadata: MetadataSignals) -> AnyView {
    let body = match &key.kind {
        DetailKind::Idle => return ().into_any(),
        DetailKind::Multi => multi_card(signals, metadata),
        DetailKind::Source(id) => source_panel(signals.source, *id),
        DetailKind::Pack { key } => entry_card(signals, key, Card::Pack, metadata),
        DetailKind::Group(key) => group::group_card(
            signals.summary,
            signals.preview,
            signals.members,
            signals.batch,
            signals.held,
            signals.lookup,
            signals.actions,
            signals.title,
            key,
        ),
        DetailKind::Entry {
            key: entry,
            metadata: editable,
            trash,
        } => {
            let card = match (*editable, *trash) {
                (true, _) => Card::File,
                (false, true) => Card::Trash,
                (false, false) => Card::Folder,
            };
            entry_card(signals, entry, card, metadata)
        }
        DetailKind::LibraryGroup => card(
            vec![
                group_detail::group_card(signals.library_group),
                actions::take_list(signals.actions),
                actions::preparing_line(signals.actions),
                export_card(signals.export),
            ],
            "file-detail-library-group",
        ),
        DetailKind::LibraryGroups => card(
            vec![
                hero::stack(signals.stack),
                summary_section(signals.summary),
                actions::take_list(signals.actions),
                actions::preparing_line(signals.actions),
                export_card(signals.export),
            ],
            "file-detail-library-groups",
        ),
    };
    let content = tiers::pad_xy(
        style::column(SpacingStep::Xxl)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0)),
        super::grid::LIST_PADDING_STEP,
        SpacingStep::Md,
    );
    widget(ScrollView::new(ScrollAxes::Vertical).with_layout(|layout| {
        layout.flex_grow = Some(1.0);
        layout.flex_shrink = Some(1.0);
        layout.flex_basis = Some(LengthSpec::Px(0.0));
        layout.min_height = Some(LengthSpec::Px(0.0));
        layout.width = Some(LengthSpec::Fill);
    }))
    .children((widget(content).children((body,)).key("file-detail-content"),))
    .key(format!(
        "file-detail-scroll-{}",
        style::key_part(&key.scroll)
    ))
    .into_any()
}

/// 名字 18px/700，下面一行小字，空时不占位。
fn section(
    title: impl Fn() -> String + Send + Clone + 'static,
    subline: impl Fn() -> String + Send + Clone + 'static,
    key: &str,
) -> AnyView {
    widget(block(SpacingStep::Xs))
        .children((
            widget(style::heading(untrack(&title)))
                .prop::<String, fields::text::value>(title)
                .key(format!("{key}-title")),
            widget(style::subline(untrack(&subline)))
                .prop::<String, HiddenWhenEmpty<fields::text::value>>(subline)
                .key(format!("{key}-subline")),
        ))
        .key(key.to_string())
        .into_any()
}

/// 选了几项、几组时的标题和下面一行。
fn summary_section(summary: Signal<SummaryView>) -> AnyView {
    section(
        move || summary.with(|view| view.title.clone()),
        move || summary.with(|view| view.subline.clone()),
        "file-detail-multi",
    )
}

/// 选了几项：叠成一摞的图、项数和总大小、标签和合集，再是一列动作；评分和文件里的信息在最后。
fn multi_card(signals: DetailSignals, metadata: MetadataSignals) -> AnyView {
    card(
        vec![
            hero::stack(signals.stack),
            summary_section(signals.summary),
            batch_words(signals.batch, signals.held),
            actions::take_list(signals.actions),
            actions::preparing_line(signals.actions),
            export_card(signals.export),
            action_list(signals.actions),
            batch_panel(signals.batch),
            take_section(metadata.take()),
            lookup_panel(signals.lookup),
        ],
        "file-detail-card",
    )
}

/// 选了一项。文件（不在回收站里）能直接改星级、备注、标签和链接，后面是能补上的信息；
/// 回收站里最下面是还原和彻底删除。
fn entry_card(signals: DetailSignals, key: &str, kind: Card, metadata: MetadataSignals) -> AnyView {
    let editable = matches!(kind, Card::File | Card::Pack);
    let entry = signals.entry;
    let read = move |pick: fn(&EntryView) -> &String| move || entry.with(|view| pick(view).clone());
    let fact = |key: &'static str, pick: fn(&EntryView) -> &String| {
        widget(style::wrapping(style::text(
            "",
            13.0,
            TextWeight::Regular,
            SemanticColorRole::Muted,
            13.0 * style::LINE_BODY,
        )))
        .prop::<String, HiddenWhenEmpty<fields::text::value>>(read(pick))
        .key(key)
    };
    let mut facts = vec![
        fact("file-detail-facts", |view| &view.facts).into_any(),
        fact("file-detail-dates", |view| &view.dates).into_any(),
        fact("file-detail-hardlink", |view| &view.hardlink).into_any(),
        fact("file-detail-protected", |view| &view.protected).into_any(),
    ];
    facts.push(open_line(signals.open_line));
    if editable {
        facts.push(metadata_link(metadata));
    }
    let picture = match kind {
        Card::Pack => hero::pack_actions(signals.hero),
        _ => hero::hero(signals.preview, signals.hero, key),
    };
    let mut parts = vec![
        picture,
        section(
            read(|view| &view.title),
            read(|view| &view.subline),
            "file-detail-section",
        ),
    ];
    if editable {
        parts.push(metadata_words(metadata));
    }
    parts.push(swatch_strip(move || {
        entry.with(|view| view.palette.clone())
    }));
    parts.push(
        widget(block(SpacingStep::Xxs))
            .children(facts)
            .key("file-detail-stats")
            .into_any(),
    );
    if kind == Card::File {
        parts.push(in_collections::single(signals.held));
    }
    if kind != Card::Trash {
        parts.push(actions::preparing_line(signals.actions));
    }
    parts.push(plugin_block_list(signals.blocks, "file-detail-plugin"));
    if kind == Card::Pack {
        parts.push(volume_list(signals.volumes));
    }
    // 压缩包的「取出来」紧跟着里面有什么；别的文件夹没有这一段。
    if kind != Card::Trash {
        parts.push(take_section(metadata.take()));
    }
    if editable {
        parts.push(completion::completion_section(metadata.completion()));
        parts.push(lookup_panel(signals.lookup));
        parts.push(metadata_more(metadata));
    }
    if kind == Card::Trash {
        parts.push(action_list(signals.actions));
    }
    card(parts, "file-detail-entry")
}

/// 单个条目的卡片写哪些。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Card {
    File,
    Folder,
    /// 打开着的压缩包，顶上只有几个图标。
    Pack,
    Trash,
}

/// 整列宽、各行隔 `step` 的一块。
fn block(step: SpacingStep) -> Stack {
    style::column(step)
        .width(LengthSpec::Fill)
        .min_width(LengthSpec::Px(0.0))
}

/// 详情里的各块，之间隔 `Xxl`。
fn card(parts: Vec<AnyView>, key: &'static str) -> AnyView {
    widget(block(SpacingStep::Xxl))
        .children(parts)
        .key(key)
        .into_any()
}

/// 「文件夹」，或者大写的扩展名。
fn type_label(row: &FileRow) -> String {
    if row.kind == "directory" {
        "文件夹".into()
    } else {
        row.extension
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .unwrap_or("文件")
            .to_uppercase()
    }
}

#[cfg(test)]
mod tests;
