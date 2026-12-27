//! 「更多信息」里的只读行：时间、原始大小、多归属位置和来源，以及
//! 它们读的那份元数据（详情卡、列表行或播放集条目）。

use super::super::plugin_ui::{PluginBlock, plugin_blocks_for};
use super::*;
use crate::backend::services::repository::FileBrowserEntry;
use crate::shell::files::RowContent;

/// 多归属位置：去掉和当前路径相同的位置，用「，」连起来。
/// 读列表行上保存的那一份。继续加载会换掉上一页目录快照，智能文件夹结果也不在那一页里。
pub(super) fn alias_locations(row: &FileRow) -> String {
    row.alias_paths
        .iter()
        .filter(|path| path.as_str() != row.path)
        .cloned()
        .collect::<Vec<_>>()
        .join("，")
}

/// 添加到资源库到来源链接的只读行。第一行不画上边线；没有内容的行不占位。
///
/// 读 [`recorded_metadata`]：详情卡叠对得上的素材详情，预览页只用列表或播放集条目。
/// 文件修改时间在元数据里没有时退回这一条自己的 `modifiedAt`，不用素材摘要上的修改时间。
pub(super) fn recorded_view(model: &ShellViewModel, row: Option<&FileRow>) -> RecordedView {
    let (metadata, modified_at) = recorded_metadata(model, row);
    let text = |key: &str| metadata_string(&metadata, key).trim().to_string();
    let file_modified = {
        let meta = metadata_string(&metadata, "fileModifiedAt");
        if meta.is_empty() { modified_at } else { meta }
    };
    RecordedView {
        added: local_time::format_or(&text("addedToLibraryAt"), "未记录"),
        created: local_time::format_or(&text("fileCreatedAt"), "未记录"),
        file_modified: local_time::format_or(&file_modified, "未记录"),
        original: super::super::inspect_library::format_original_size(raw_number(
            &metadata,
            "originalSizeBytes",
        )),
        indexed_tags: row.map(|row| row.tags.join("，")).unwrap_or_default(),
        aliases: row.map(alias_locations).unwrap_or_default(),
        origin_title: text("originTitle"),
        source_url: text("sourceUrl"),
    }
}

/// 只读行用的元数据和修改时间。元数据见 [`card_entry_metadata`]。
/// 文件修改时间在元数据里没有时退回这一条自己的 `modifiedAt`。
pub(super) fn recorded_metadata(
    model: &ShellViewModel,
    row: Option<&FileRow>,
) -> (BTreeMap<String, Value>, String) {
    if !super::super::files_view::previewing(model) && row.is_none() {
        eprintln!("Nana 详情卡只读行找不到列表条目，不拿素材详情硬填");
    }
    (
        card_entry_metadata(model, row),
        row.map(|row| row.modified_at.clone()).unwrap_or_default(),
    )
}

/// 详情卡自定义行和只读行共用的元数据，补全也读这一份。
///
/// 预览页：当前列表优先，没有再看播放集条目，都没有才用素材详情；不读编辑草稿。
/// 详情卡：素材 id 对得上时详情盖到列表上，同键以详情为准；
/// 对不上或还没读回时只用列表。没有的键不补。
pub(super) fn card_entry_metadata(
    model: &ShellViewModel,
    row: Option<&FileRow>,
) -> BTreeMap<String, Value> {
    if super::super::files_view::previewing(model) {
        if let Some(row) = row {
            // 没读到内容的、重查以前读的，用已经读回的详情。
            let unread = row.content != RowContent::Ready;
            let detail = model.files.detail_metadata(row.asset_id.as_deref());
            return row.metadata_over(detail.filter(|_| unread));
        }
        let path = model.inspect.target_path.as_deref().unwrap_or("");
        let listed = playlist_entry_metadata(model, path);
        if !listed.is_empty() {
            return listed;
        }
        // 从同组列表打开的成员可能不在当前目录里，这时只有素材详情有它的元数据。
        return model
            .files
            .detail_metadata(model.inspect.current_asset_id())
            .cloned()
            .unwrap_or_default();
    }
    let Some(row) = row else {
        return BTreeMap::new();
    };
    row.metadata_over(model.files.detail_metadata(row.asset_id.as_deref()))
}

/// 预览页右列的插件信息块。素材不在当前列表里时，按读回的详情凑出模板要读的那一行。
pub(in crate::shell) fn viewed_blocks(model: &ShellViewModel) -> Vec<PluginBlock> {
    if !super::super::files_view::previewing(model) {
        return Vec::new();
    }
    if let Some(row) = target_row(model) {
        return plugin_blocks_for(model, row);
    }
    let inspect = &model.inspect;
    let Some((path, asset_id)) = inspect.open_path().zip(inspect.current_asset_id()) else {
        return Vec::new();
    };
    let entry = FileBrowserEntry {
        work_folder: None,
        modified_at: Some(inspect.facts.modified_at.clone()),
        thumbnail_path: inspect.facts.thumbnail_path.clone(),
        metadata: card_entry_metadata(model, None),
        asset_kind: inspect.current_asset_kind().map(str::to_string),
        ..unlisted_entry(path, &inspect.facts.extension, asset_id)
    };
    plugin_blocks_for(model, &FileRow::from_entry(&entry))
}

/// 不在当前列表里的一个文件，只知道路径、扩展名和素材编号。
pub(in crate::shell) fn unlisted_entry(
    path: &str,
    extension: &str,
    asset_id: &str,
) -> FileBrowserEntry {
    FileBrowserEntry {
        work_folder: None,
        path: path.to_string(),
        name: path.rsplit('/').next().unwrap_or(path).to_string(),
        kind: "file".into(),
        extension: Some(extension.to_string()),
        size_bytes: None,
        size_label: None,
        modified_at: None,
        asset_id: Some(asset_id.to_string()),
        status: None,
        thumbnail_path: None,
        thumbnail_custom: false,
        hardlink_group_id: None,
        hardlink_state: None,
        tags: Vec::new(),
        alias_paths: Vec::new(),
        folder_metadata: None,
        metadata: BTreeMap::new(),
        is_virtual: false,
        asset_kind: None,
        asset_group: None,
        thumbnail_size: None,
        provider_id: None,
        provider_item_id: None,
        source_payload: None,
        local_absolute_path: None,
    }
}

/// 补全读的那一份元数据，和 [`card_entry_metadata`] 同一条。
pub(in crate::shell) fn current_card_metadata(model: &ShellViewModel) -> BTreeMap<String, Value> {
    card_entry_metadata(model, target_row(model))
}

/// 播放集条目自己的元数据。正在放的是另一张时，不用打开着的这一页，也不拿素材详情补。
pub(super) fn playlist_entry_metadata(
    model: &ShellViewModel,
    path: &str,
) -> BTreeMap<String, Value> {
    let listed = model.player.listed.as_ref();
    let playing = model
        .player
        .queue
        .iter()
        .find(|item| !item.transient)
        .map(|item| item.playlist_id.as_str());
    let page = match (playing, listed) {
        (Some(playing), Some(page)) if page.playlist.playlist_id != playing => {
            eprintln!("Nana 预览只读行不拿另一张播放集的元数据：{path}");
            return BTreeMap::new();
        }
        (_, Some(page)) => page,
        (Some(_), None) => {
            eprintln!("Nana 正在播放的播放集没有条目元数据，只读行不拿素材详情补：{path}");
            return BTreeMap::new();
        }
        (None, None) => return BTreeMap::new(),
    };
    let Some(item) = page.items.iter().find(|item| item.path == path) else {
        return BTreeMap::new();
    };
    match item.metadata.as_ref() {
        Some(Value::Object(map)) => map
            .iter()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect(),
        Some(other) => {
            eprintln!("Nana 播放集条目的元数据不是对象，只读行不采用：{path}：{other}");
            BTreeMap::new()
        }
        None => BTreeMap::new(),
    }
}

/// 取字符串：只有字符串算数，别的类型当成空，不退回另一份元数据。
pub(super) fn metadata_string(metadata: &BTreeMap<String, Value>, key: &str) -> String {
    match metadata.get(key) {
        Some(Value::String(value)) => value.clone(),
        Some(other) => {
            eprintln!("Nana 元数据 {key} 不是字符串：{other}");
            String::new()
        }
        None => String::new(),
    }
}

/// 取数字：只认有限数字。键在但类型不对时记日志，不当成列表上的旧值。
pub(super) fn raw_number(metadata: &BTreeMap<String, Value>, key: &str) -> Option<f64> {
    match metadata.get(key) {
        Some(Value::Number(number)) => {
            number
                .as_f64()
                .filter(|value| value.is_finite())
                .or_else(|| {
                    eprintln!("Nana 元数据 {key} 不是有限数字");
                    None
                })
        }
        Some(other) => {
            eprintln!("Nana 元数据 {key} 不是数字：{other}");
            None
        }
        None => None,
    }
}

/// 测试读当前文件的只读行。
#[cfg(test)]
pub(in crate::shell) fn recorded_rows(model: &ShellViewModel) -> RecordedView {
    recorded_view(model, target_row(model))
}

/// 只读行：左边标签，右边值。没有内容的行不占位。
pub(super) fn recorded_rows_view(recorded: Signal<RecordedView>) -> AnyView {
    let row = |label: &str, key: &str, pick: fn(&RecordedView) -> &String| {
        let value = move || recorded.with(|view| pick(view).clone());
        widget(fact_frame())
            .visible(move || recorded.with(|view| !pick(view).is_empty()))
            .children((
                fact_label(label, key),
                widget(style::value(nana_ui::runtime::view::untrack(value)))
                    .prop::<String, fields::text::value>(value)
                    .key(format!("{key}-value")),
            ))
            .key(key.to_string())
            .into_any()
    };
    widget(block(SpacingStep::Md))
        .children((
            row("加入资源库", "inspect-recorded-added", |view| {
                &view.added
            }),
            row("创建时间", "inspect-recorded-created", |view| {
                &view.created
            }),
            row("文件修改", "inspect-recorded-modified", |view| {
                &view.file_modified
            }),
            row("原始大小", "inspect-recorded-bytes", |view| {
                &view.original
            }),
            row("索引标签", "inspect-indexed-tags", |view| {
                &view.indexed_tags
            }),
            row("多归属位置", "inspect-alias-paths", |view| {
                &view.aliases
            }),
            row("来源标题", "inspect-origin-title", |view| {
                &view.origin_title
            }),
            source_link_row(recorded),
        ))
        .key("inspect-recorded")
        .into_any()
}

/// 一行：标签定宽在左，值占满剩下的宽，长了折行。
fn fact_frame() -> Stack {
    style::row(SpacingStep::Md)
        .align(AlignSpec::Start)
        .width(LengthSpec::Fill)
        .min_width(LengthSpec::Px(0.0))
}

/// 标签占的宽，六个字排得下。
const FACT_LABEL: f32 = 72.0;

fn fact_label(label: &str, key: &str) -> AnyView {
    let mut node = style::row_label(label).nowrap(true);
    let layout = Arc::make_mut(&mut node.style.layout);
    layout.width = Some(LengthSpec::Px(FACT_LABEL));
    layout.flex_shrink = Some(0.0);
    widget(node).key(format!("{key}-label")).into_any()
}

/// 自定义字段的一行，和只读行同一种画法。值是常量。
pub(super) fn fact(label: &str, value: String, key: &str) -> AnyView {
    widget(fact_frame())
        .children((
            fact_label(label, key),
            widget(style::value(value)).key(format!("{key}-value")),
        ))
        .key(key.to_string())
        .into_any()
}

/// 来源链接：地址后面是「打开链接」「复制链接」两个 26 方的描边按钮。
/// 悬停提示就是按钮名。只有 http、https、mailto、tel 才能打开（`host_api::openable_url`）。
/// 点下时现读地址。没有地址时不占位。
fn source_link_row(recorded: Signal<RecordedView>) -> AnyView {
    let url = move || recorded.with(|view| view.source_url.clone());
    let value = style::value(recorded.with_untracked(|view| view.source_url.clone()));
    let openable = move || recorded.with(|view| openable_url(&view.source_url));
    let actions = widget(style::row(SpacingStep::Xs).grow(0.0).shrink(0.0))
        .key("inspect-source-actions")
        .children((
            source_action(EXTERNAL_LINK, "inspect-source-open", "打开链接")
                .prop::<bool, fields::icon_button::disabled>(move || !openable())
                .on_cx(move |_, _: &Activate, cx| {
                    let url = recorded.with_untracked(|view| view.source_url.clone());
                    if openable_url(&url) {
                        cx.dispatch_program_all(ShellMessage::Input(
                            InputMessage::OpenExternalUrl { url },
                        ));
                    } else {
                        eprintln!("Nana 来源链接不能打开：{url}");
                    }
                }),
            source_action(COPY, "inspect-source-copy", "复制链接").on_cx(
                move |_, _: &Activate, cx| {
                    let url = recorded.with_untracked(|view| view.source_url.clone());
                    if url.is_empty() {
                        eprintln!("Nana 没有可复制的来源链接");
                        return;
                    }
                    cx.dispatch_program_all(ShellMessage::Files(FilesMessage::CopyText(url)));
                },
            ),
        ));
    widget(fact_frame())
        .visible(move || recorded.with(|view| !view.source_url.is_empty()))
        .children((
            fact_label("来源链接", "inspect-source"),
            widget(value)
                .prop::<String, fields::text::value>(url)
                .key("inspect-source-value"),
            actions,
        ))
        .key("inspect-source")
        .into_any()
}

/// 来源链接旁按钮的边长。
const SOURCE_ACTION: f32 = 26.0;

/// 来源链接旁的 26 方按钮。`title` 是无障碍名和悬停提示。
///
/// 平时弱色图标、`--bg` 底、`--border-soft` 发丝边。悬停时图标改正文色、边框改强调色。
/// 打不开的链接停用时，图标和边框按主题的停用不透明度档盖在按钮底色上，
/// 深浅等同整枚淡到这一档，但不再整枚淡一层。
pub(super) fn source_action(icon: Icon, key: &str, title: &'static str) -> El<IconButton> {
    let mut button = IconButton::new(icon, title)
        .with_tooltip(title)
        .colors_from_style();
    button.style.set_foreground(Some(SemanticColorRole::Muted));
    button
        .style
        .set_background(Some(SemanticColorRole::Background));
    button.style.set_border(None);
    button.style.set_radius(Some(RadiusTier::Sm));
    button.style.set_control_height(None);
    button.style.set_control_padding_x(None);
    button.style = button
        .style
        .clone()
        .border(SemanticColorRole::BorderSoft, tiers::hairline_px());
    tiers::border(Arc::make_mut(&mut button.style.layout), 1);
    let hover = SemanticPaint {
        foreground: Some(SemanticColorRole::Text),
        border: Some(SemanticColorRole::Accent),
        background: Some(SemanticColorRole::Background),
        ..SemanticPaint::default()
    };
    button.style.interaction.hovered = hover;
    button.style.interaction.pressed = hover;
    button.style.interaction.disabled = SemanticPaint {
        foreground_mix: Some(nana_ui_core::SemanticColorMix::new(
            SemanticColorRole::Muted,
            SemanticColorRole::Background,
            crate::theme_map::tiers::DISABLED_OPACITY,
        )),
        border_mix: Some(nana_ui_core::SemanticColorMix::new(
            SemanticColorRole::BorderSoft,
            SemanticColorRole::Background,
            crate::theme_map::tiers::DISABLED_OPACITY,
        )),
        background: Some(SemanticColorRole::Background),
        ..SemanticPaint::default()
    };
    let layout = Arc::make_mut(&mut button.style.layout);
    // 26 方：图标按钮档是 22、小号控件是 28，没有 26 这一档，照写像素。
    layout.width = Some(LengthSpec::Px(SOURCE_ACTION));
    layout.height = Some(LengthSpec::Px(SOURCE_ACTION));
    layout.min_width = Some(LengthSpec::Px(SOURCE_ACTION));
    layout.min_height = Some(LengthSpec::Px(SOURCE_ACTION));
    layout.padding_left = Some(LengthSpec::Px(0.0));
    layout.padding_right = Some(LengthSpec::Px(0.0));
    layout.padding_top = Some(LengthSpec::Px(0.0));
    layout.padding_bottom = Some(LengthSpec::Px(0.0));
    layout.flex_grow = Some(0.0);
    layout.flex_shrink = Some(0.0);
    widget(button).key(key.to_string())
}
