//! 15 个验收页使用和产品窗口同一套表面。
//!
//! 只填已经存在的仓库、预览、播放和任务状态，不发新的领域请求。有仓库的页面都从共用夹具底子
//! 的工作区起步（`shell/acceptance/base_scene.rs`），状态经过真实消息归约。

use super::{InspectEffect, ShellPage, ShellViewModel};
use crate::frame_clock::FrameStep;

/// 离屏场景没有真实帧时钟，一帧按 16ms 推进。
const SCENE_FRAME: FrameStep = FrameStep::millis(16);
/// 等检视延时最多推进的帧数：64 帧约 1 秒，产品的搜索等 250ms、自动保存等 260ms。
const TIMER_FRAMES: usize = 64;

/// 按页面填上对应的产品表面。加载页保持启动步骤，其余页面进入已有仓库或空库。
pub(super) fn seed(model: &mut ShellViewModel) {
    match model.page {
        ShellPage::Loading => shell_scenes::seed_loading(model),
        ShellPage::EmptyRepository => shell_scenes::seed_empty(model),
        ShellPage::Error => shell_scenes::seed_error(model),
        ShellPage::FileList => seed_base(model),
        ShellPage::SelectedFile => {
            seed_base(model);
            model.inspect.begin_selection("assets/cover.png");
        }
        ShellPage::Playlists => player_scenes::seed_playlists(model),
        ShellPage::PluginSettings => admin_scenes::seed_plugin_settings(model),
        ShellPage::TaskRunning => admin_scenes::seed_task(model, false),
        ShellPage::PlaybackRunning => player_scenes::seed_playback(model),
        ShellPage::TaskCancelling => admin_scenes::seed_task(model, true),
        ShellPage::Conflict => files_scenes::seed_conflict(model),
        ShellPage::UnsavedEdit => files_scenes::seed_unsaved_edit(model),
        ShellPage::Settings => admin_scenes::seed_settings(model),
        ShellPage::SettingsError => admin_scenes::seed_settings_error(model),
        ShellPage::Keys => shell_scenes::seed_keys(model),
        ShellPage::Logs => admin_scenes::seed_logs(model),
    }
}

/// 铺上共用底子的工作区：默认资源库、根目录三条、目录树 assets → covers、网格展示。
fn seed_base(model: &mut ShellViewModel) {
    Base::default().seed(model);
}

/// 按产品帧时钟推进搜索和自动保存的延时，直到排下 `pick` 认得的请求。
/// 同一批里别的请求和场景无关，一起丢掉。等满 `TIMER_FRAMES` 帧还没有就返回空。
fn await_inspect_effect<T>(
    model: &mut ShellViewModel,
    pick: impl Fn(InspectEffect) -> Option<T>,
) -> Option<T> {
    for _ in 0..TIMER_FRAMES {
        super::poll_timers(model, SCENE_FRAME);
        if let Some(found) = model.inspect.take_effects().into_iter().find_map(&pick) {
            return Some(found);
        }
    }
    None
}

use base_scene::Base;
use files_scenes::PAGE_PDF;
#[cfg(test)]
pub(super) use files_scenes::asset_detail;

mod admin_scenes;
pub(super) mod archive_scenes;
mod base_scene;
mod book_scenes;
pub(crate) use book_scenes::answer_pages;
mod client_scenes;
mod collection_scenes;
mod condition_scenes;
pub(super) mod continue_scenes;
mod design_scenes;
pub(super) mod duplicate_scenes;
#[cfg(test)]
pub(super) use design_scenes::answer_designs;
mod ebook_scenes;
mod facet_scenes;
mod files_scenes;
mod font_scenes;
#[cfg(test)]
pub(super) use font_scenes::{answer_fonts, family_scene};
mod gather_scenes;
mod group_scenes;
mod image_scenes;
pub(super) mod launch_scenes;
pub(super) mod library_scenes;
mod lookup_scenes;
mod model_scenes;
mod operation_scenes;
pub(super) mod studio_wall_scene;
mod tag_scenes;
mod take_scenes;
#[cfg(test)]
pub(super) use model_scenes::answer_models;
mod player_scenes;
#[cfg(test)]
pub(super) use player_scenes::preview_scene_with;
mod plugin_fixtures;
mod search_scenes;
mod shell_scenes;
mod source_scenes;

/// 离屏会话换主题、量到舞台大小以后，书的页照新的样子再排再画。产品里这些由后台任务做。
pub fn answer_books(model: &mut ShellViewModel, dark: bool) {
    if model.read.dark() != dark {
        let message = super::read_page::ReadMessage::Dark(dark);
        model.reduce(super::read_page::read_message(message));
    }
    answer_pages(model);
}

/// 补上的表面，给离屏验收出画面。数字和像素都不编造。
/// 各面板的对照场景放在各自的 `acceptance_*.rs` 里，这里只汇总。
pub fn gap_models() -> Vec<(&'static str, ShellViewModel)> {
    #[cfg(test)]
    super::files_view::reset_row_click_state();
    let scenes = all().map(|(name, build)| (name, build())).collect();
    #[cfg(test)]
    super::files_view::reset_row_click_state();
    scenes
}

/// 只搭这一个。单测要用几百次，每次把全部场景搭一遍太慢。
#[cfg(test)]
pub fn scene(name: &str) -> ShellViewModel {
    let (_, build) = all()
        .find(|(scene, _)| *scene == name)
        .unwrap_or_else(|| panic!("没有场景 {name}"));
    super::files_view::reset_row_click_state();
    let model = build();
    super::files_view::reset_row_click_state();
    model
}

/// 一个场景：名字和怎么搭。
pub(super) type Scene = (&'static str, fn() -> ShellViewModel);

fn all() -> impl Iterator<Item = Scene> {
    [
        shell_scenes::SCENES,
        files_scenes::SCENES,
        files_scenes::organize_scenes::SCENES,
        library_scenes::SCENES,
        lookup_scenes::SCENES,
        take_scenes::SCENES,
        player_scenes::SCENES,
        group_scenes::SCENES,
        image_scenes::SCENES,
        book_scenes::SCENES,
        ebook_scenes::SCENES,
        font_scenes::SCENES,
        model_scenes::SCENES,
        design_scenes::SCENES,
        launch_scenes::SCENES,
        studio_wall_scene::SCENES,
        archive_scenes::SCENES,
        admin_scenes::SCENES,
        search_scenes::SCENES,
        condition_scenes::SCENES,
        facet_scenes::SCENES,
        source_scenes::SCENES,
        continue_scenes::SCENES,
        client_scenes::SCENES,
        operation_scenes::SCENES,
        duplicate_scenes::SCENES,
        gather_scenes::SCENES,
        collection_scenes::SCENES,
        tag_scenes::SCENES,
    ]
    .into_iter()
    .flatten()
    .copied()
}
