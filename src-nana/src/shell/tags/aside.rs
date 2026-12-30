//! 标签页右边一列：选着的标签用在哪、能改什么；有没做完的改动时说还差哪几项、怎么办。

use nana_ui::icons_tabler::{CIRCLES_RELATION, TRASH};
use nana_ui::runtime::view::{AnyView, IntoView, computed, css, each, fields, untrack, widget};
use nana_ui::runtime::{
    Activate, AlignSpec, IconGlyph, LengthSpec, RadiusTier, SemanticColorRole, Stack, Text,
    TextHorizontalAlignment,
};
use nana_ui_core::{ControlSize, SpacingStep, TextWeight};

use super::super::ShellViewModel;
use super::super::files_view::style::{self, ButtonLook, Height, Inset, key_part};
use super::super::files_view::{PreviewLook, thumbnail_box};
use super::super::sidebar::EAGLE_PLUGIN_ID;
use super::change::{self, ChangeMessage, Left, change_message};
use super::change_card::{PRIMARY, last_part};
use super::page::{TagsSignals, anchored, editing, word};
use super::{TagField, TagsMessage, merge_choices, palette, picks, tags_message};
use crate::backend::services::repository::{TagDescription, UnfinishedTagChange};

/// 例图和没改成的那几张多大，画板给的尺寸。
const SAMPLE: f32 = 60.0;
const FAILED: f32 = 40.0;
const SAMPLES: usize = 4;
/// 没改成的最多列几项，别的说个数。
const FAILURES: usize = 8;
const ICON: f32 = 16.0;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct ThumbView {
    id: String,
    look: PreviewLook,
}

/// 选着的标签。`name` 空的是没有选。
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct AsideView {
    pub name: String,
    count: usize,
    /// 在哪一组，空的是没分组。
    pub group_id: String,
    group: String,
    /// 自己的颜色，没有就跟着组。
    pub color: Option<String>,
    samples: Vec<ThumbView>,
    /// 还有哪些地方写着它，一处一行。
    places: Vec<String>,
    old_names: Vec<String>,
    /// 能换到的组：编号和名字，最后是「没分组」。
    pub groups: Vec<(String, String)>,
    /// 能并过去的标签，照打的字找到的。
    pub merges: Vec<String>,
}

pub(super) fn project(model: &ShellViewModel) -> AsideView {
    let state = &model.tags;
    let tag = state.selected().and_then(|name| state.tag(name));
    let Some(tag) = tag else {
        return AsideView::default();
    };
    let detail = state.detail();
    let samples = detail.into_iter().flat_map(|detail| &detail.used.samples);
    let samples = samples.take(SAMPLES).map(|sample| ThumbView {
        id: sample.asset_id.clone(),
        look: look(model, sample.thumbnail_path.clone()),
    });
    let group_id = tag.group_id.clone().unwrap_or_default();
    let groups = state.list().into_iter().flat_map(|list| &list.groups);
    let groups = groups.map(|group| (group.group_id.clone(), group.name.clone()));
    let merges = merge_choices(model, &tag.name).into_iter();
    AsideView {
        name: tag.name.clone(),
        count: tag.count,
        group: match state.group(&group_id) {
            Some(group) => group.name.clone(),
            None => "没分组".into(),
        },
        group_id,
        color: tag.color.clone(),
        samples: samples.collect(),
        places: detail.map(places).unwrap_or_default(),
        old_names: detail
            .map(|detail| detail.old_names.clone())
            .unwrap_or_default(),
        groups: groups
            .chain(std::iter::once((String::new(), "没分组".into())))
            .collect(),
        merges: merges.map(|tag| tag.name.clone()).collect(),
    }
}

/// 缩略图画什么：槽一直写着，纹理到了才画。
fn look(model: &ShellViewModel, thumbnail: Option<String>) -> PreviewLook {
    let ready = |path: &String| model.files.cover_ready(path);
    PreviewLook {
        texture: thumbnail.clone().filter(ready),
        slot: thumbnail,
        ..PreviewLook::default()
    }
}

fn places(detail: &TagDescription) -> Vec<String> {
    let used = &detail.used;
    let smart = used.smart_folders.iter();
    let smart = smart.map(|folder| format!("「{}」的条件里有它", folder.name));
    let folders = used.folders.iter();
    let folders = folders.map(|path| format!("「{}」收进来的都加它", last_part(path)));
    let rules = used.watch_rules.iter();
    let rules = rules.map(|rule| {
        let source = last_part(&rule.source_path);
        format!("盯着「{source}」收进来的都加它")
    });
    let actions = used.actions.iter();
    let actions = actions.map(|action| format!("仓库动作「{}」会写上它", action.name));
    smart.chain(folders).chain(rules).chain(actions).collect()
}

/// 没改成的一项。
#[derive(Clone, Debug, PartialEq)]
struct FailureView {
    key: String,
    look: PreviewLook,
    name: String,
    error: String,
}

/// 停下没改完的那一次。
#[derive(Clone, Debug, PartialEq)]
pub(super) struct StuckView {
    pub change_id: String,
    title: String,
    says: String,
    failures: Vec<FailureView>,
    busy: bool,
}

pub(super) fn project_stuck(model: &ShellViewModel) -> Option<StuckView> {
    let change = change::stuck(model)?;
    let repository = model.workspace.active_repository();
    let eagle = repository.is_some_and(|item| item.backend_plugin_id == EAGLE_PLUGIN_ID);
    let assets = change::failed_assets(model).collect::<Vec<_>>();
    let failures = change.failures.iter().take(FAILURES).enumerate();
    let failures = failures.map(|(index, failure)| {
        let asset = assets
            .iter()
            .find(|asset| asset.asset_id == failure.asset_id);
        FailureView {
            key: format!("{index}-{}", key_part(&failure.asset_id)),
            look: look(model, asset.and_then(|asset| asset.thumbnail_path.clone())),
            name: match (failure.path.as_str(), failure.asset_id.as_str()) {
                ("", _) => change::records(change).into(),
                (folder, "") => format!("盯着「{}」", last_part(folder)),
                (path, _) => title(last_part(path)),
            },
            error: failure.error.clone(),
        }
    });
    let (title, says) = words(model, change, eagle);
    Some(StuckView {
        change_id: change.change_id.clone(),
        title,
        says,
        failures: failures.collect(),
        busy: change::busy(model),
    })
}

/// 文件名去掉扩展名，和文件列表里写的一样。
fn title(name: &str) -> String {
    let stem = name.rsplit_once('.').map(|(stem, _)| stem);
    let stem = stem.filter(|stem| !stem.is_empty()).unwrap_or(name);
    stem.to_string()
}

/// 标题和下面一句：哪一样没写成，别的怎样了。只有写回 Eagle 的才说写回。
fn words(model: &ShellViewModel, change: &UnfinishedTagChange, eagle: bool) -> (String, String) {
    let names = change.from.join("、");
    let records = change::records(change);
    let (missed, did) = match eagle {
        true => ("没写回 Eagle", "写回去"),
        false => ("没改好", "改好"),
    };
    let (title, says) = match change::left(model, change) {
        Left::Assets(left) => {
            let rest = match change::wrote_count(model, &change.change_id) {
                Some(0) => String::new(),
                Some(wrote) => format!("其余 {wrote} 项已经{did}了。"),
                None => format!("其余的已经{did}了。"),
            };
            let place = if eagle { "在 Eagle 里" } else { "" };
            // 取消和断电的没试过，说不上没写回。
            let missed = if change.failures.is_empty() {
                "没改好"
            } else {
                missed
            };
            let title = format!("{left} 项{missed}");
            (title, format!("{rest}这 {left} 项{place}还叫「{names}」"))
        }
        Left::Records => (
            format!("{records}{missed}"),
            format!("素材都已经改好了，{records}里还写着「{names}」"),
        ),
        Left::Rules(left) => (
            format!("{left} 条监视规则没改好"),
            format!("素材、{records}都已经改好了，规则里还写着「{names}」"),
        ),
        Left::Rest => (
            "还没做完".to_string(),
            format!("素材都已经改好了，{records}还没改"),
        ),
    };
    let what = match change.into {
        Some(_) => "合并",
        None => "删除",
    };
    (title, format!("{says}，写好以前这次{what}不算完"))
}

/// 这一列里的句子：13px。
fn small(text: impl Into<String>, role: SemanticColorRole) -> Text {
    style::text(
        text,
        13.0,
        TextWeight::Regular,
        role,
        13.0 * style::LINE_BODY,
    )
}

fn muted(text: impl Into<String>) -> Text {
    small(text, SemanticColorRole::Muted)
}

/// 能点的词。
fn body(text: impl Into<String>) -> Text {
    small(text, SemanticColorRole::Text)
}

fn sentence() -> Stack {
    Stack::row(0.0).wrap(true).align(AlignSpec::Center)
}

/// 选着的标签。
pub(super) fn detail(signals: TagsSignals, name: String) -> AnyView {
    let view = signals.view;
    let read = move |pick: fn(&AsideView) -> String| move || view.with(|view| pick(&view.aside));
    let bind = |pick: fn(&AsideView) -> String| {
        widget(muted("").nowrap(true)).prop::<String, fields::text::value>(read(pick))
    };
    let title = {
        let at = editing(TagField::Name, &name);
        let shown = name.clone();
        let look = style::text(
            name.clone(),
            22.0,
            TextWeight::Bold,
            SemanticColorRole::Text,
            30.0,
        );
        anchored(
            signals,
            "tags-name",
            "改名",
            picks::WIDTH,
            at.clone(),
            word(look, move || shown.clone()),
            move || picks::name_panel(signals, at.clone()),
        )
    };
    let look_at = name.clone();
    let used = widget(sentence()).children((
        bind(|view| format!("{} 项在用，", view.count)),
        style::word_action(
            "tags-look",
            "去看",
            || Some(true),
            move || Some(tags_message(TagsMessage::Look(look_at.clone()))),
        ),
    ));
    let group = {
        let at = editing(TagField::Group, &name);
        anchored(
            signals,
            "tags-group-word",
            "换一组",
            picks::WIDTH,
            at.clone(),
            word(body(""), read(|view| view.group.clone())),
            move || picks::group_choice(signals, at.clone()),
        )
    };
    let color = {
        let at = editing(TagField::Color, &name);
        let label = read(|view| match &view.color {
            Some(color) => palette::color_name(color).to_string(),
            None => "跟着组".into(),
        });
        anchored(
            signals,
            "tags-color-word",
            "换颜色",
            picks::WIDTH,
            at.clone(),
            word(body(""), label),
            move || picks::color_panel(signals, at.clone()),
        )
    };
    let grouped = move || view.with(|view| !view.aside.group_id.is_empty());
    let place = widget(sentence()).children((
        bind(|view| match view.group_id.is_empty() {
            true => String::new(),
            false => "在「".into(),
        })
        .visible(grouped),
        group,
        bind(|view| match view.group_id.is_empty() {
            true => "，颜色".into(),
            false => "」组，颜色".into(),
        }),
        color,
    ));
    let merge = {
        let at = editing(TagField::Merge, &name);
        anchored(
            signals,
            "tags-merge",
            "并到别的标签",
            picks::WIDTH,
            at.clone(),
            action_line(),
            move || picks::merge_panel(signals, at.clone()),
        )
    };
    let gone = name;
    let mut delete = style::styled_button("删掉这个标签", Some(TRASH), action_look())
        .content_align(TextHorizontalAlignment::Start);
    std::sync::Arc::make_mut(&mut delete.style.layout).width = Some(LengthSpec::Fill);
    let delete = widget(delete)
        .key("tags-delete")
        .on_cx(move |_, _: &Activate, cx| {
            cx.dispatch_program_all(change_message(ChangeMessage::Ask {
                from: gone.clone(),
                into: None,
            }));
        });
    widget(style::column(SpacingStep::Xxl).width(LengthSpec::Fill))
        .children((
            widget(style::column(SpacingStep::Xs)).children((title, used, place)),
            samples(signals),
            lines(signals),
            old_names(signals),
            widget(Stack::column(0.0).width(LengthSpec::Fill)).children((merge, delete)),
        ))
        .key("tags-aside-detail")
        .into_any()
}

fn action_look() -> ButtonLook {
    ButtonLook {
        height: Height::Control(ControlSize::Large),
        padding_x: Inset::None,
        foreground: SemanticColorRole::Danger,
        radius: RadiusTier::Md,
        icon_size: ICON,
        gap: SpacingStep::Lg,
        ..ButtonLook::TOOLBAR
    }
}

/// 「并到别的标签」这一行，点了在下面挑。
fn action_line() -> AnyView {
    let line = style::row(SpacingStep::Lg)
        .align(AlignSpec::Center)
        .width(LengthSpec::Fill)
        .with_layout(|layout| {
            crate::theme_map::tiers::control_height(layout, ControlSize::Large, true);
        });
    widget(line)
        .children((
            widget(
                IconGlyph::new(CIRCLES_RELATION)
                    .size(ICON)
                    .role(SemanticColorRole::Text),
            ),
            widget(style::text(
                "并到别的标签",
                13.0,
                TextWeight::Medium,
                SemanticColorRole::Text,
                13.0 * style::LINE_BODY,
            )),
        ))
        .into_any()
}

fn samples(signals: TagsSignals) -> AnyView {
    let view = signals.view;
    let ids = computed(move || {
        view.with(|view| {
            let ids = view.aside.samples.iter().map(|sample| sample.id.clone());
            ids.collect::<Vec<_>>()
        })
    });
    each(ids, String::clone, move |id| {
        let key = format!("tags-sample-{}", key_part(&id));
        let look = move || {
            view.with(|view| {
                let sample = view.aside.samples.iter().find(|sample| sample.id == id);
                sample.map(|sample| sample.look.clone()).unwrap_or_default()
            })
        };
        thumbnail_box(look, SAMPLE, SAMPLE, RadiusTier::Md, &key)
    })
    .css(css! { flex-direction: row; flex-wrap: wrap; gap: theme(space-md); })
    .visible(move || view.with(|view| !view.aside.samples.is_empty()))
    .key("tags-samples")
    .into_any()
}

/// 还写着它的地方，一处一行。
fn lines(signals: TagsSignals) -> AnyView {
    let view = signals.view;
    let places = computed(move || view.with(|view| view.aside.places.clone()));
    each(places, String::clone, |place| {
        widget(style::wrapping(muted(place))).into_any()
    })
    .css(css! { gap: theme(space-xs); })
    .visible(move || view.with(|view| !view.aside.places.is_empty()))
    .key("tags-places")
    .into_any()
}

/// 以前叫什么。不想再换的点「不再换」。
fn old_names(signals: TagsSignals) -> AnyView {
    let view = signals.view;
    let names = computed(move || view.with(|view| view.aside.old_names.clone()));
    each(names, String::clone, |name| {
        let kept = name.clone();
        widget(sentence())
            .children((
                widget(muted(format!(
                    "以前叫「{name}」，再收到这个名字会自动换过来"
                ))),
                style::text_action(
                    format!("tags-keep-{}", key_part(&name)),
                    || "不再换".into(),
                    SemanticColorRole::Accent,
                    || Some(true),
                    move || Some(tags_message(TagsMessage::Keep(kept.clone()))),
                ),
            ))
            .into_any()
    })
    .css(css! { gap: theme(space-md); })
    .visible(move || view.with(|view| !view.aside.old_names.is_empty()))
    .key("tags-old-names")
    .into_any()
}

/// 停下没改完的。
pub(super) fn stuck(signals: TagsSignals) -> AnyView {
    let view = signals.view;
    let read = move |pick: fn(&StuckView) -> String| {
        move || view.with(|view| view.stuck.as_ref().map(pick).unwrap_or_default())
    };
    let rows = computed(move || {
        view.with(|view| {
            let failures = view.stuck.as_ref().map(|stuck| stuck.failures.clone());
            failures.unwrap_or_default()
        })
    });
    let rows = each(rows, |row: &FailureView| row.key.clone(), failure)
        .css(css! { gap: theme(space-lg); })
        .key("tags-failures");
    let id = move || view.with_untracked(|view| view.stuck.as_ref().map(|s| s.change_id.clone()));
    let idle = move || view.with(|view| view.stuck.as_ref().is_some_and(|stuck| !stuck.busy));
    let retry = widget(style::styled_button("再写一次", None, PRIMARY).disabled(!untrack(idle)))
        .prop::<bool, fields::button::disabled>(move || !idle())
        .key("tags-retry-change")
        .on_cx(move |_, _: &Activate, cx| {
            if let Some(id) = id() {
                cx.dispatch_program_all(change_message(ChangeMessage::Retry(id)));
            }
        });
    let abandon = style::text_action(
        "tags-abandon-change",
        || "整个撤掉".into(),
        SemanticColorRole::Accent,
        move || Some(idle()),
        move || Some(change_message(ChangeMessage::Abandon(id()?))),
    );
    widget(style::column(SpacingStep::Xxl).width(LengthSpec::Fill))
        .children((
            widget(style::column(SpacingStep::Sm)).children((
                widget(style::wrapping(style::heading("")))
                    .prop::<String, fields::text::value>(read(|stuck| stuck.title.clone()))
                    .key("tags-stuck-title"),
                widget(style::wrapping(muted("")))
                    .prop::<String, fields::text::value>(read(|stuck| stuck.says.clone()))
                    .key("tags-stuck-says"),
            )),
            rows,
            widget(style::row(SpacingStep::Xxl).align(AlignSpec::Center))
                .children((retry, abandon)),
        ))
        .key("tags-stuck")
        .into_any()
}

fn failure(row: FailureView) -> AnyView {
    let look = row.look.clone();
    let key = format!("tags-failure-{}", row.key);
    widget(style::row(SpacingStep::Lg).align(AlignSpec::Center))
        .children((
            thumbnail_box(
                move || look.clone(),
                FAILED,
                FAILED,
                RadiusTier::Md,
                &format!("{key}-thumb"),
            ),
            widget(
                Stack::column(0.0)
                    .min_width(LengthSpec::Px(0.0))
                    .shrink(1.0),
            )
            .children((
                widget(style::wrapping(style::body(row.name))),
                widget(style::wrapping(style::small_muted(row.error))),
            )),
        ))
        .key(key)
        .into_any()
}
