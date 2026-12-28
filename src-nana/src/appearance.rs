//! 外观：设置里的主题和圆角落到 Nana 主题与宿主。
//!
//! 主题模式、圆角半径和圆角形状合成一份 Nana `ThemeDefinition`，整页跟着变：主题模式交给
//! 宿主（窗口底色、标题栏，经 `ApplicationState::theme`）和文档（调色板），圆角半径换成
//! `RadiusTier` 刻度，「平滑 / 普通」换成主题的圆角形状（CSS `superellipse(2)` / 圆弧）。
//! 对话框的站位、分区、开合动效和身后的遮罩也归主题，写进 [`DialogRecipe`] 和 [`EffectTokens`]，深浅两套相同。
//! 滚动条同样归主题：尺寸、颜色、动效和显隐策略写进 `ThemeMetrics::scrollbar` 和 [`ScrollbarRecipe`]，
//! 所有滚动区共用一份浮层滚动条。
//! 只有外观真的变了才重新编译和安装；失败只记日志，宿主和文档都保留上一份主题。

use std::sync::Arc;

use nana_ui::runtime::{Easing, LengthSpec, RuntimeDocument, SemanticColorRole, ViewportAxis};
use nana_ui::theme::{
    CompiledTheme, CornerShape, DialogInsets, DialogMotion, DialogRecipe, EffectTokens,
    FieldChrome, InputRecipe, RadiusTier, RecipeTransition, SCROLLBAR_METRICS, ScrollbarMetrics,
    ScrollbarMotion, ScrollbarRecipe, ScrollbarVisibility, SelectRecipe, SemanticColor,
    ThemeAppearance, ThemeDefinition, ThemeId, ThemeMetrics, builtin_theme_arc, linear_scrim_alpha,
};
use nana_ui_core::{
    EasingRole, MotionRole, SemanticColorMix, SpacingStep, TypeRole, TypographyTokens,
};
use nana_ui_platform::SystemAppearance;

use crate::shell::ShellViewModel;
use crate::theme_map;
use crate::theme_map::tiers;

/// 设置落到画面上的外观。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Appearance {
    pub mode: ThemeAppearance,
    /// 圆角半径基数，已夹在 0–20。
    pub corner_radius: f32,
    /// 「平滑」画超椭圆（CSS `superellipse(2)`），「普通」画圆弧。
    pub smooth_corners: bool,
}

impl Appearance {
    /// 从壳层设置读出外观。
    ///
    /// 浅色、深色照设置；跟随系统时用宿主报告的系统外观，读不到时用默认的深色。
    pub fn from_shell(shell: &ShellViewModel, system: Option<SystemAppearance>) -> Self {
        Self {
            mode: theme_mode(&shell.settings.theme, system),
            corner_radius: theme_map::clamp_corner_radius(shell.admin.corner_radius as f32),
            smooth_corners: smooth_corners(&shell.admin.corner_style),
        }
    }

    /// 离屏验收用：主题模式由会话指定，圆角半径照设置。
    pub fn for_mode(shell: &ShellViewModel, mode: ThemeAppearance) -> Self {
        Self {
            mode,
            corner_radius: theme_map::clamp_corner_radius(shell.admin.corner_radius as f32),
            smooth_corners: smooth_corners(&shell.admin.corner_style),
        }
    }

    /// 这份外观对应的主题定义。身份按模式区分，半径和圆角形状进度量；对话框配方和遮罩
    /// 深浅两套相同，遮罩以外的效果令牌沿用同模式的内置主题。
    pub fn definition(self) -> ThemeDefinition {
        // 设置只给出浅色和深色；自定义外观按默认的深色处理。
        let (id, mode) = match self.mode {
            ThemeAppearance::Light => (ThemeId::new("momobako.light"), ThemeAppearance::Light),
            ThemeAppearance::Dark | ThemeAppearance::Custom => {
                (ThemeId::new("momobako.dark"), ThemeAppearance::Dark)
            }
        };
        let shape = if self.smooth_corners {
            CornerShape::SQUIRCLE
        } else {
            CornerShape::Round
        };
        let base = ThemeDefinition::for_appearance(mode);
        let effects = modal_effects(base.effects);
        let metrics = ThemeMetrics {
            scrollbar: SCROLLBAR,
            ..theme_map::corner_metrics(self.corner_radius)
        };
        base.with_metrics(metrics)
            .with_corner_shape(shape)
            .with_effects(effects)
            .with_dialog(dialog_recipe())
            .with_scrollbar(scrollbar_recipe())
            .with_recipe(input_recipe())
            .with_recipe(select_recipe())
            .with_id(id)
    }
}

/// 滚动条的尺寸：12px 宽的悬停和拖动区贴着滚动区的边（车道不内缩），里面 4px 的滑块，悬停和拖动都
/// 不变粗，最短 24px。NanaUI 把滑块放在车道正中，竖条离右边 4px、横条离底边 4px。
const SCROLLBAR: ScrollbarMetrics = ScrollbarMetrics {
    thickness: 12.0,
    thumb_thickness: 4.0,
    thumb_active_thickness: 4.0,
    thumb_min_length: 24.0,
    track_inset: 0.0,
    page_fraction: SCROLLBAR_METRICS.page_fraction,
};
/// 滑块淡入淡出都是 480ms；理由都没了以后先停的时长
/// （`DEFAULT_HIDE_DELAY`）也是 480ms。
const SCROLLBAR_FADE_MS: u16 = 480;

/// 滚动条的颜色、动效和显隐：浮层滚动条，不占宽度；指针在滚动区上、滚动或
/// 拖动时淡入 `--border-strong` 的胶囊滑块，没有轨道，悬停和拖动都不换色；理由都没了以后停 480ms 再淡出。
/// 所有滚动区跟着这一份策略，不逐个写。
fn scrollbar_recipe() -> ScrollbarRecipe {
    let thumb = SemanticColorMix::role(SemanticColorRole::BorderStrong);
    ScrollbarRecipe {
        visibility: ScrollbarVisibility::AutoHide,
        thumb,
        thumb_hot: thumb,
        thumb_active: thumb,
        track_hot: None,
        track_resident: None,
        motion: ScrollbarMotion {
            fade_in: RecipeTransition::new(SCROLLBAR_FADE_MS, STANDARD_EASE),
            fade_out: RecipeTransition::new(SCROLLBAR_FADE_MS, STANDARD_EASE),
            hide_delay_ms: SCROLLBAR_FADE_MS,
            ..ScrollbarMotion::DEFAULT
        },
        ..ScrollbarRecipe::DEFAULT
    }
}

/// 输入框的框：有焦点时描强调色边（`DESIGN.md` 8.2）。NanaUI 默认换成了中性描边，这里写明。
const FIELD: FieldChrome = FieldChrome {
    focus_border: SemanticColorRole::FocusBorder,
    ..FieldChrome::DEFAULT
};

/// 单行和多行输入框的配方，只改有焦点时的描边。
fn input_recipe() -> InputRecipe {
    InputRecipe {
        field: FIELD,
        ..InputRecipe::DEFAULT
    }
}

/// 下拉框的配方：带搜索的和菜单式的跟输入框同一种焦点描边，`Select` 自己的描边照 NanaUI 默认；
/// 有焦点时底色不变（NanaUI 默认会加深一档）。
fn select_recipe() -> SelectRecipe {
    SelectRecipe {
        field: FieldChrome {
            focus_background_mix: SemanticColorMix::role(SemanticColorRole::Background),
            ..FIELD
        },
        ..SelectRecipe::DEFAULT
    }
}

/// `.modal-overlay { padding-top: 12vh }`：卡片离窗口顶边的距离，窗口高的百分比。
const DIALOG_TOP_VH: f32 = 12.0;
/// `.modal-card { max-height: 72vh }`。
const DIALOG_MAX_HEIGHT_VH: f32 = 72.0;
/// 标题行的最小高度：工作正文档（默认 14px）、行高 1.55 的行盒。NanaUI 的标题按常规行高排，比它矮。
const DIALOG_HEADER_LINE: f32 = TypographyTokens::DEFAULT.size(TypeRole::Section) * 1.55;
/// 标题前图标的格子：头部图标都是 14px。
const DIALOG_ICON_SIZE: f32 = 14.0;
/// 标题右侧关闭位的格子：`.repository-export-dialog__close` 24 见方。
const DIALOG_CLOSE_SIZE: f32 = 24.0;
/// `.dialog-card__header` 和 `.dialog-card__actions` 的 `gap`：`Md` 档（默认 8）。
const DIALOG_GAP: f32 = tiers::space_px(SpacingStep::Md);
/// `.modal-overlay { background: rgba(0, 0, 0, .45) }` 的不透明度，装进主题前换算到线性光。
const SCRIM_CSS_ALPHA: f32 = 0.45;
/// `.modal-overlay { backdrop-filter: blur(2px) }`：高斯标准差。
const SCRIM_BLUR: f32 = 2.0;
/// 遮罩和卡片淡入：主题动效的浮层透明度档（`MotionRole::MenuOpacity`，默认 160ms）。
const DIALOG_FADE_MS: u16 = tiers::motion_ms(MotionRole::MenuOpacity);
/// 卡片移回原位：浮层弹出档（`MotionRole::MenuPop`，默认 180ms），曲线是强调档。
const DIALOG_MOVE_MS: u16 = tiers::motion_ms(MotionRole::MenuPop);
/// `.modal-enter-from .modal-card { transform: translateY(-8px) scale(.98) }` 的位移。
const DIALOG_ENTER_OFFSET: f32 = -8.0;
/// 同上，起点的缩放。
const DIALOG_ENTER_SCALE: f32 = 0.98;
/// 淡入淡出的曲线：主题的标准缓动档。
const STANDARD_EASE: Easing = tiers::easing(EasingRole::Standard);

/// 对话框卡片的配方：
/// 距顶 12vh、最高 72vh、`--radius-xl`；标题行和正文内边距上下 `Xl`、左右 `Xxl`（默认 12/14），底栏上下 `Lg`
/// （默认 10），标题行下和底栏上各一条 `--border-soft` 发丝线；标题行 `align-items: center`、间距 `Md`；
/// 开场遮罩按浮层透明度档淡入，卡片从上方 8px、0.98 倍处按弹出档移回，退场倒放。
fn dialog_recipe() -> DialogRecipe {
    DialogRecipe {
        top: LengthSpec::Viewport {
            axis: ViewportAxis::Height,
            value: DIALOG_TOP_VH,
        },
        max_height: LengthSpec::Viewport {
            axis: ViewportAxis::Height,
            value: DIALOG_MAX_HEIGHT_VH,
        },
        icon_size: DIALOG_ICON_SIZE,
        close_size: DIALOG_CLOSE_SIZE,
        header_gap: DIALOG_GAP,
        header_min_height: DIALOG_HEADER_LINE,
        radius: RadiusTier::Xl,
        header: DialogInsets::symmetric(
            tiers::space_px(SpacingStep::Xl),
            tiers::space_px(SpacingStep::Xxl),
        ),
        body: DialogInsets::symmetric(
            tiers::space_px(SpacingStep::Xl),
            tiers::space_px(SpacingStep::Xxl),
        ),
        body_bottom_alone: None,
        footer: DialogInsets::symmetric(
            tiers::space_px(SpacingStep::Lg),
            tiers::space_px(SpacingStep::Xxl),
        ),
        action_gap: DIALOG_GAP,
        header_divider: Some(SemanticColorRole::BorderSoft),
        footer_divider: Some(SemanticColorRole::BorderSoft),
        motion: DialogMotion {
            scrim: RecipeTransition::new(DIALOG_FADE_MS, STANDARD_EASE),
            card_fade: RecipeTransition::new(DIALOG_FADE_MS, STANDARD_EASE),
            card_move: RecipeTransition::new(DIALOG_MOVE_MS, tiers::easing(EasingRole::Emphasized)),
            enter_offset_y: DIALOG_ENTER_OFFSET,
            enter_scale: DIALOG_ENTER_SCALE,
        },
        ..DialogRecipe::DEFAULT
    }
}

/// 对话框身后的遮罩：45% 黑和 2px 背景模糊，深浅主题相同。画家在线性光里合成，
/// CSS 的不透明度换算成同样暗的线性值；别的效果令牌（投影、媒体遮罩）照基础主题。
fn modal_effects(base: EffectTokens) -> EffectTokens {
    EffectTokens {
        modal_scrim: SemanticColor::rgba(0.0, 0.0, 0.0, linear_scrim_alpha(SCRIM_CSS_ALPHA)),
        modal_scrim_blur: SCRIM_BLUR,
        ..base
    }
}

/// 设置里的主题名换成主题模式。未知值按跟随系统处理并记日志。
pub fn theme_mode(theme: &str, system: Option<SystemAppearance>) -> ThemeAppearance {
    match theme {
        "light" => ThemeAppearance::Light,
        "dark" => ThemeAppearance::Dark,
        other => {
            if other != "system" {
                eprintln!("Nana 未知的主题设置，按跟随系统处理：{other}");
            }
            match system {
                Some(SystemAppearance::Light) => ThemeAppearance::Light,
                Some(SystemAppearance::Dark) | None => ThemeAppearance::Dark,
            }
        }
    }
}

/// 设置里的圆角形状。未知值按平滑处理并记日志（Windows 默认平滑）。
fn smooth_corners(style: &str) -> bool {
    match style {
        "smooth" => true,
        "round" => false,
        other => {
            eprintln!("Nana 未知的圆角形状，按平滑处理：{other}");
            true
        }
    }
}

/// 把外观编译后装进文档，返回装上的主题。只改圆角形状时运行时只重画、不重排。
/// 编译或安装失败记日志并返回 `None`，文档保留原主题。
pub fn install(
    document: &mut RuntimeDocument,
    appearance: Appearance,
) -> Option<Arc<CompiledTheme>> {
    let theme = match appearance.definition().compile() {
        Ok(theme) => Arc::new(theme),
        Err(error) => {
            eprintln!("Nana 外观编译失败：{error}");
            return None;
        }
    };
    match document.context_mut().set_theme_tokens(theme.clone()) {
        Ok(_) => Some(theme),
        Err(error) => {
            eprintln!("Nana 外观安装失败：{error}");
            None
        }
    }
}

/// 启动时宿主要用的主题（窗口还没有文档）。编译失败记日志，退回同模式的内置主题。
pub(crate) fn initial_theme(appearance: Appearance) -> Arc<CompiledTheme> {
    match appearance.definition().compile() {
        Ok(theme) => Arc::new(theme),
        Err(error) => {
            eprintln!("Nana 启动外观编译失败，先用内置主题：{error}");
            builtin_theme_arc(appearance.mode)
        }
    }
}

/// 每帧比对设置和已装外观，变了才重新安装，并把新主题交给宿主。装不上时下一帧再试。
pub(crate) fn sync(app: &mut crate::MomoBakoApplication, document: &mut RuntimeDocument) {
    let wanted = Appearance::from_shell(&app.shell, app.system_appearance);
    if app.applied_appearance == Some(wanted) {
        return;
    }
    if let Some(theme) = install(document, wanted) {
        app.applied_appearance = Some(wanted);
        app.theme = theme;
    }
}

/// 宿主报告系统深浅色变化。返回外观是否因此改变，改变时需要重画。
pub(crate) fn note_system_appearance(
    app: &mut crate::MomoBakoApplication,
    system: SystemAppearance,
) -> bool {
    let before = Appearance::from_shell(&app.shell, app.system_appearance);
    app.system_appearance = Some(system);
    Appearance::from_shell(&app.shell, app.system_appearance) != before
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_themes_win_and_system_follows_the_host() {
        assert_eq!(
            theme_mode("light", Some(SystemAppearance::Dark)),
            ThemeAppearance::Light
        );
        assert_eq!(
            theme_mode("dark", Some(SystemAppearance::Light)),
            ThemeAppearance::Dark
        );
        assert_eq!(
            theme_mode("system", Some(SystemAppearance::Light)),
            ThemeAppearance::Light
        );
        assert_eq!(theme_mode("system", None), ThemeAppearance::Dark);
        assert_eq!(
            theme_mode("sepia", Some(SystemAppearance::Light)),
            ThemeAppearance::Light
        );
    }

    #[test]
    fn appearance_reads_settings_and_clamps_the_radius() {
        let mut shell = ShellViewModel::default();
        shell.settings.theme = "light".into();
        shell.admin.corner_radius = 32.0;
        shell.admin.corner_style = "round".into();
        let appearance = Appearance::from_shell(&shell, None);
        assert_eq!(appearance.mode, ThemeAppearance::Light);
        assert_eq!(appearance.corner_radius, 20.0);
        assert!(!appearance.smooth_corners);
        let compiled = appearance.definition().compile().expect("主题能编译");
        assert_eq!(compiled.metrics().radius_md, 20.0);
        assert_eq!(compiled.metrics().corner_shape, CornerShape::Round);
        shell.admin.corner_style = "smooth".into();
        let smooth = Appearance::from_shell(&shell, None)
            .definition()
            .compile()
            .expect("主题能编译");
        assert_eq!(smooth.metrics().corner_shape, CornerShape::SQUIRCLE);
    }

    /// 输入框和带搜索的下拉框有焦点时描强调色边，不用 NanaUI 默认的中性描边。
    #[test]
    fn focused_fields_take_the_accent_border() {
        for theme in ["light", "dark"] {
            let mut shell = ShellViewModel::default();
            shell.settings.theme = theme.into();
            let compiled = Appearance::from_shell(&shell, None)
                .definition()
                .compile()
                .expect("主题能编译");
            let recipes = compiled.recipes();
            for (name, field) in [
                ("输入框", recipes.input().field),
                ("下拉框", recipes.select().field),
            ] {
                assert_eq!(
                    field.focus_border,
                    SemanticColorRole::FocusBorder,
                    "{theme} {name}"
                );
            }
        }
    }

    /// 深浅两套都装得上，装进文档以后对话框配方和遮罩是上面写定的值；遮罩以外的效果令牌
    /// 照同模式的内置主题。
    #[test]
    fn both_themes_install_with_the_dialog_recipe_and_scrim() {
        for mode in [ThemeAppearance::Light, ThemeAppearance::Dark] {
            let mut shell = ShellViewModel::default();
            shell.settings.theme = if mode == ThemeAppearance::Light {
                "light"
            } else {
                "dark"
            }
            .into();
            let mut document =
                RuntimeDocument::new(nana_ui::runtime::DocumentId::new(1).expect("id"));
            assert!(
                install(&mut document, Appearance::from_shell(&shell, None)).is_some(),
                "{mode:?} 主题装不上"
            );
            let theme = document.context().world().theme();
            assert_eq!(theme.appearance(), mode);

            let dialog = theme.recipes().dialog();
            assert!(
                (dialog.top_in(1200.0, 800.0) - 96.0).abs() < 1e-3,
                "距顶 12vh"
            );
            assert!((dialog.top_in(960.0, 600.0) - 72.0).abs() < 1e-3);
            assert!(
                (dialog.max_height_in(1200.0, 800.0) - 576.0).abs() < 1e-3,
                "最高 72vh"
            );
            assert_eq!(dialog.radius, RadiusTier::Xl);
            assert_eq!(dialog.header, DialogInsets::new(12.0, 12.0, 14.0));
            assert_eq!(dialog.body, DialogInsets::new(12.0, 12.0, 14.0));
            assert_eq!(
                dialog.body_bottom(false),
                12.0,
                "没有底栏时正文照 CSS 留 12"
            );
            assert_eq!(dialog.footer, DialogInsets::new(10.0, 10.0, 14.0));
            assert_eq!((dialog.action_gap, dialog.header_gap), (8.0, 8.0));
            assert_eq!(
                (
                    dialog.icon_size,
                    dialog.close_size,
                    dialog.header_min_height
                ),
                (14.0, 24.0, 14.0 * 1.55)
            );
            assert_eq!(dialog.header_divider, Some(SemanticColorRole::BorderSoft));
            assert_eq!(dialog.footer_divider, Some(SemanticColorRole::BorderSoft));
            let motion = dialog.motion;
            assert_eq!(
                (
                    motion.scrim.millis,
                    motion.card_fade.millis,
                    motion.card_move.millis
                ),
                (160, 160, 180)
            );
            assert_eq!(motion.scrim.easing, Easing::EaseOutCubic);
            assert_eq!(
                motion.card_move.easing,
                Easing::CubicBezier([0.2, 0.8, 0.2, 1.0])
            );
            assert_eq!((motion.enter_offset_y, motion.enter_scale), (-8.0, 0.98));

            let effects = theme.effects();
            let scrim = effects.modal_scrim;
            assert_eq!((scrim.r, scrim.g, scrim.b), (0.0, 0.0, 0.0));
            assert!(
                (scrim.a - (1.0 - 0.55_f32.powf(2.2))).abs() < 1e-4,
                "CSS 的 45% 黑换到线性光约 0.732：{}",
                scrim.a
            );
            assert_eq!(effects.modal_scrim_blur, 2.0);
            let builtin = builtin_theme_arc(mode).effects();
            assert_eq!(
                EffectTokens {
                    modal_scrim: builtin.modal_scrim,
                    modal_scrim_blur: builtin.modal_scrim_blur,
                    ..effects
                },
                builtin
            );
        }
    }

    /// 设计令牌 `--radius-2xl` 的大块表面（播放条、播放集面板和搜索、插件、日志的
    /// 工作台面板）写 2xl 档：圆角是装上的主题给的两倍基数；改了圆角半径重新安装，同一批节点跟着变。
    #[test]
    fn large_surfaces_follow_the_installed_2xl_radius() {
        use crate::shell::view_harness::ShellHarness;
        use crate::shell::{ShellPage, ShellViewModel};
        let scene = |name: &str| {
            let catalog = crate::shell::acceptance_gap_models();
            let found = catalog.into_iter().find(|(scene, _)| *scene == name);
            Box::new(found.unwrap_or_else(|| panic!("没有场景 {name}")).1)
        };
        // 模型很大，一次只建一个，放在堆上。
        let models: [&dyn Fn() -> Box<ShellViewModel>; 6] = [
            &|| scene("live-files"),
            &|| {
                // 有正在播放的条目，文件页才放播放条。
                let mut playing = scene("live-files");
                playing.player.current_id = Some("gone".into());
                playing
            },
            &|| scene("playlist-open"),
            &|| scene("search-results"),
            &|| Box::new(ShellViewModel::for_page(ShellPage::PluginSettings)),
            &|| Box::new(ShellViewModel::for_page(ShellPage::Logs)),
        ];
        let mut keys = std::collections::BTreeSet::new();
        for model in models {
            let mut shell = model();
            let mut harness = ShellHarness::mount((*shell).clone());
            let mut surfaces = Vec::new();
            for radius in [8.0, 13.0] {
                shell.admin.corner_radius = radius;
                assert!(
                    install(
                        &mut harness.window.document,
                        Appearance::from_shell(&shell, None)
                    )
                    .is_some(),
                    "主题装不上"
                );
                harness.flush();
                let context = harness.document().context();
                let world = context.world();
                if surfaces.is_empty() {
                    surfaces = world
                        .document_order(harness.document().document())
                        .into_iter()
                        .filter(|id| {
                            world
                                .node_style(*id)
                                .is_some_and(|style| style.radius_tier() == Some(RadiusTier::Xxl))
                        })
                        .collect();
                    keys.extend(surfaces.iter().filter_map(|id| {
                        context
                            .assembly_path(*id)?
                            .rsplit('/')
                            .next()
                            .map(str::to_string)
                    }));
                }
                for id in &surfaces {
                    let resolved = world
                        .extract_nodes(&[*id])
                        .first()
                        .and_then(|node| node.source_style.layout.border_radius);
                    assert_eq!(
                        resolved,
                        Some(radius as f32 * 2.0),
                        "{:?} 的圆角没有跟着主题的 2xl 档",
                        context.assembly_path(*id)
                    );
                }
            }
        }
        for key in [
            "player-card",
            "playlist-page",
            "search-workbench-panel",
            "admin-plugin-panel",
            "admin-log-panel",
        ] {
            assert!(keys.contains(key), "{key} 没有写 2xl 档：{keys:?}");
        }
    }

    /// 深浅两套都装上浮层滚动条的尺寸和配方；滚动条只重画，不改布局。
    #[test]
    fn both_themes_install_the_overlay_scrollbar() {
        for mode in [ThemeAppearance::Light, ThemeAppearance::Dark] {
            let appearance = Appearance {
                mode,
                corner_radius: 8.0,
                smooth_corners: true,
            };
            let theme = appearance.definition().compile().expect("主题能编译");
            assert_eq!(theme.metrics().scrollbar, SCROLLBAR);
            let recipe = theme.recipes().scrollbar();
            assert_eq!(recipe.visibility, ScrollbarVisibility::AutoHide);
            let border_strong = SemanticColorMix::role(SemanticColorRole::BorderStrong);
            assert_eq!(
                [recipe.thumb, recipe.thumb_hot, recipe.thumb_active],
                [border_strong; 3],
                "悬停和拖动都不换色"
            );
            assert_eq!(
                (recipe.track_hot, recipe.track_resident),
                (None, None),
                "没有轨道"
            );
            let motion = recipe.motion;
            assert_eq!(
                (
                    motion.fade_in.millis,
                    motion.fade_out.millis,
                    motion.hide_delay_ms
                ),
                (480, 480, 480)
            );
            assert_eq!(motion.fade_out.easing, Easing::EaseOutCubic);
            assert!(theme.metrics().same_layout(&ThemeMetrics {
                scrollbar: SCROLLBAR_METRICS,
                ..theme.metrics()
            }));
        }
    }

    /// 指针进到能滚的滚动区以后，淡入贴着右边的 4px `--border-strong` 滑块，没有轨道；滑块叠在内容上，
    /// 内容的宽度和没显示时一样。
    #[test]
    fn hovered_scroll_areas_fade_in_the_overlay_thumb() {
        use crate::shell::view_harness::ShellHarness;
        use crate::shell::{ShellPage, ShellViewModel};
        use nana_ui::runtime::scene_contract::ScrollbarBars;

        let mut shell = ShellViewModel::for_page(ShellPage::Settings);
        shell.settings.theme = "dark".into();
        let mut harness = ShellHarness::mount_at(shell.clone(), 960.0, 600.0);
        assert!(
            install(
                &mut harness.window.document,
                Appearance::from_shell(&shell, None)
            )
            .is_some(),
            "主题装不上"
        );
        harness.finish_motion();
        let scroll = harness.keyed("settings-scroll").expect("设置页的滚动区");
        let world =
            |harness: &ShellHarness| harness.document().context().world().scrollbar_bars(scroll);
        let content = |harness: &ShellHarness| {
            let document = harness.document();
            let world = document.context().world();
            let child = world
                .document_order(document.document())
                .into_iter()
                .find(|id| world.parent_id(*id) == Some(scroll));
            child.and_then(|child| world.layout_box(child))
        };
        assert!(world(&harness).is_none(), "指针不在滚动区上时不画滚动条");
        let resting = content(&harness).expect("滚动内容");

        let (x, y) = harness.center(scroll);
        harness.pointer(
            nana_ui::PointerPhase::Move,
            x,
            y,
            nana_ui::InputModifiers::default(),
        );
        harness.finish_motion();
        let Some(ScrollbarBars {
            vertical: Some(bar),
            horizontal: None,
        }) = world(&harness)
        else {
            panic!("指针在设置页上时竖向滚动条要显示：{:?}", world(&harness));
        };
        let bounds = harness
            .document()
            .context()
            .world()
            .layout_box(scroll)
            .expect("滚动区的布局盒");
        let border_strong = harness
            .document()
            .context()
            .world()
            .style_model()
            .color(SemanticColorRole::BorderStrong);
        assert_eq!(bar.thumb.width, 4.0, "滑块 4px");
        assert_eq!(bar.lane.width, 12.0, "悬停和拖动区 12px");
        assert!(
            (bounds.x + bounds.width - (bar.lane.x + bar.lane.width)).abs() < 0.01,
            "车道贴着滚动区右边"
        );
        assert!(
            (bounds.x + bounds.width - (bar.thumb.x + bar.thumb.width) - 4.0).abs() < 0.01,
            "滑块在车道正中，离右边 4px"
        );
        assert_eq!(
            bar.thumb_background,
            border_strong.as_rgba_array(),
            "淡入完是不透明的 --border-strong"
        );
        assert_eq!(bar.track_background, None, "没有轨道");
        assert_eq!(
            content(&harness),
            Some(resting),
            "滚动条叠在内容上，不占布局"
        );
    }

    #[test]
    fn installing_twice_keeps_the_document_on_the_new_radius() {
        let mut document = RuntimeDocument::new(nana_ui::runtime::DocumentId::new(1).expect("id"));
        let mut shell = ShellViewModel::default();
        shell.settings.theme = "dark".into();
        shell.admin.corner_radius = 8.0;
        assert!(install(&mut document, Appearance::from_shell(&shell, None)).is_some());
        shell.admin.corner_radius = 12.0;
        assert!(install(&mut document, Appearance::from_shell(&shell, None)).is_some());
        let metrics = document.context().world().style_model().metrics;
        assert_eq!(metrics.radius_md, 12.0);
    }
}
