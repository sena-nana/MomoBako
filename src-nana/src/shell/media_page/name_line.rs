//! 画面下面的一行：这一集或这一卷叫什么、在一整套里是第几个，右边是加入播放集和这个文件的菜单。

use nana_ui::icons_tabler::PLUS;
use nana_ui::runtime::view::fields::{self, HiddenWhenEmpty};
use nana_ui::runtime::view::{AnyView, IntoView, widget};
use nana_ui::runtime::{AlignSpec, LengthSpec, SemanticColorRole};
use nana_ui_core::{SpacingStep, TextWeight};

use super::{Medium, PageSignals};
use crate::shell::ShellViewModel;
use crate::shell::files_view::style::{self, column, row};
use crate::shell::group_list::{self, playlist_menu};
use crate::shell::inspect_view::{file_actions, preview_folder, preview_name};
use crate::shell::read_page;
use crate::shell::work_page::{PageParts, plain, plus_mark};

/// 叫什么、第几个。
#[derive(Clone, Debug, Default, PartialEq)]
pub(in crate::shell) struct NameView {
    title: String,
    /// 「第 4 集，已看 3 集」；没有组时是所在的文件夹。
    line: String,
}

impl NameView {
    pub(super) fn project(model: &ShellViewModel) -> Self {
        let Some(medium) = super::medium(model) else {
            return Self::default();
        };
        // 文字书和有目录的书写自己的名字、读了多少。
        if let Some((title, line)) = read_page::headline(model) {
            return Self { title, line };
        }
        if medium == Medium::Book
            && let Some((title, line)) = group_list::volume_heading(model)
        {
            return Self { title, line };
        }
        let (_, rows) = group_list::episode_list(model);
        let title = rows.into_iter().find(|row| row.current);
        Self {
            title: title.map_or_else(|| preview_name(model), |row| row.title),
            line: group_list::episode_line(model).unwrap_or_else(|| preview_folder(model)),
        }
    }
}

/// 名字和第几集在左，加入播放集和这个文件的菜单在右。
pub(in crate::shell) fn name_line(signals: PageSignals, parts: PageParts) -> AnyView {
    let (name, group) = (signals.name, signals.group);
    let title = style::wrapping(style::text(
        "",
        22.0,
        TextWeight::Bold,
        SemanticColorRole::Text,
        22.0 * 1.35,
    ));
    let words = widget(
        column(SpacingStep::Xs)
            .min_width(LengthSpec::Px(0.0))
            .grow(1.0)
            .shrink(1.0)
            .with_layout(|layout| layout.flex_basis = Some(LengthSpec::Px(0.0))),
    )
    .children((
        widget(title)
            .prop::<String, fields::text::value>(move || name.with(|name| name.title.clone()))
            .key("watch-title"),
        widget(style::subline(""))
            .prop::<String, HiddenWhenEmpty<fields::text::value>>(move || {
                name.with(|name| name.line.clone())
            })
            .key("watch-line"),
    ));
    let add = widget(row(SpacingStep::Xs).grow(0.0).shrink(0.0))
        .visible(move || group.with(Option::is_some))
        .children((playlist_menu(
            group,
            plain(PLUS, "加入播放集").style,
            plus_mark(),
        ),));
    widget(
        row(SpacingStep::Md)
            .align(AlignSpec::Start)
            .width(LengthSpec::Fill)
            .min_width(LengthSpec::Px(0.0))
            .grow(0.0)
            .shrink(0.0),
    )
    .children((words, add, file_actions(parts.head)))
    .key("watch-name")
    .into_any()
}
