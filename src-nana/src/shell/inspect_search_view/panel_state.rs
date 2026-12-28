//! 搜索面板的投影和常驻信号。
//!
//! [`SearchPanelView`] 从 ViewModel 算出搜索面板要显示的文案、状态和结果行，按显示的样子算好；
//! [`SearchPanelSignals`] 在主区块的常驻作用域里建（`RouteSignals`），同步时只写变了的部分。
//! 结果行放进 Store，按「仓库 + 素材 id」做键（没有素材 id 的按路径），行内字段各自绑定：
//! 再搜一次只换变了的行，留下的行节点不动。

use nana_ui::runtime::view::{Signal, Store, signal, store};

use super::super::ShellViewModel;
use super::super::admin::style::key_part;
use super::super::inspect::SearchRow;
use super::super::inspect::search::HIT_BATCH;
use super::super::row_sync::sync_rows;
use super::presenter;

/// 搜索面板要显示的东西。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SearchPanelView {
    pub head: SearchHead,
    pub status: SearchStatus,
    /// 结果行；结果列表不占位时为空，不建藏起来的行。
    pub hits: Vec<HitRow>,
}

/// 页头：结果数量、搜的是什么、能不能存成智能文件夹。
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct SearchHead {
    pub title: String,
    pub summary: String,
    pub can_save: bool,
    /// 还有结果没画出来时，「再显示 200 个」按钮的文字。
    pub more: String,
}

/// 页头下面的状态块：哪几块显示、写什么。
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct SearchStatus {
    /// 搜索失败的原因，空时不显示错误行。
    pub error: String,
    pub searching: bool,
    /// 空状态的标题和说明；有结果列表时为 `None`。
    pub empty: Option<(String, String)>,
    /// 结果列表占位：有仓库，并且正在搜索或有结果。正在搜索时列表为空也占一个间距，和旧视图一样。
    pub listed: bool,
}

/// 一条结果。`node_key` 是行的身份，也拼进节点键。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct HitRow {
    pub node_key: String,
    pub repo_id: String,
    pub asset_id: String,
    pub filename: String,
    /// 「仓库 / 路径」。
    pub detail: String,
    /// 封面的缩略图文件，没有时为空。
    pub cover: String,
    /// 封面的纹理在，能画。
    pub cover_ready: bool,
    /// 资源库类型声明的字段。整批结果用同一组字段，没有值的留空，上下才对得齐。
    pub fields: Vec<HitField>,
    /// 标签、颜色、形状和评分；认不出资源库类型时还有格式。
    pub chips: Vec<HitChip>,
}

/// 结果行右侧的一列字段。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct HitField {
    pub index: usize,
    pub text: String,
    /// 时长列。
    pub time: bool,
}

/// 结果行右侧的一枚芯片。芯片没有自己的编号，身份是位置加文字（格式和标签可能同名）。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct HitChip {
    pub index: usize,
    pub text: String,
}

impl SearchPanelView {
    /// 从 ViewModel 取搜索面板的投影，取舍和旧视图 `search_panel` 一致。
    pub(crate) fn project(model: &ShellViewModel) -> Self {
        let inspect = &model.inspect;
        let no_repository = model.workspace.repositories.is_empty();
        let empty = if no_repository {
            Some((
                "还没有可搜索的资源库".to_string(),
                "先在资源库页面添加一个仓库，再执行跨仓库搜索。".to_string(),
            ))
        } else if !inspect.searching && inspect.results.is_empty() {
            presenter::empty_result(model).map(|(title, message)| (title.to_string(), message))
        } else {
            None
        };
        let shown = &inspect.results;
        let hidden = inspect.search_ui.rest.count;
        let listed = !no_repository && (inspect.searching || !inspect.results.is_empty());
        Self {
            head: SearchHead {
                title: presenter::result_title(model),
                summary: presenter::summary(model),
                can_save: model.workspace.active_repo_id.is_some()
                    && !model.navigation_locked()
                    && inspect.can_save_search(),
                more: if listed && hidden > 0 {
                    format!("再显示 {} 个（还有 {hidden} 个）", hidden.min(HIT_BATCH))
                } else {
                    String::new()
                },
            },
            status: SearchStatus {
                error: inspect.search_error.clone(),
                searching: inspect.searching,
                empty,
                listed,
            },
            hits: if listed {
                let fields = presenter::result_fields(model);
                shown
                    .iter()
                    .map(|row| HitRow::from_row(row, &fields, model))
                    .collect()
            } else {
                Vec::new()
            },
        }
    }
}

impl HitRow {
    fn from_row(row: &SearchRow, fields: &[String], model: &ShellViewModel) -> Self {
        // 没有素材 id 的结果按路径区分，免得同仓库的几条撞成一个键。
        let identity = if row.asset_id.is_empty() {
            row.path.as_str()
        } else {
            row.asset_id.as_str()
        };
        Self {
            node_key: key_part(&format!("{}:{identity}", row.repo_id)),
            repo_id: row.repo_id.clone(),
            asset_id: row.asset_id.clone(),
            filename: row.filename.clone(),
            detail: format!("{} / {}", row.repo_name, row.path),
            cover_ready: row
                .thumbnail_path
                .as_deref()
                .is_some_and(|path| model.files.cover_ready(path)),
            cover: row.thumbnail_path.clone().unwrap_or_default(),
            fields: fields
                .iter()
                .enumerate()
                .map(|(index, field)| HitField {
                    index,
                    text: presenter::result_field(row, field),
                    time: field == "durationMs",
                })
                .collect(),
            chips: presenter::result_chips(row, fields)
                .into_iter()
                .enumerate()
                .map(|(index, text)| HitChip { index, text })
                .collect(),
        }
    }

    /// 节点键、仓库和素材 id。
    pub(super) fn identity(self) -> (String, String, String) {
        (self.node_key, self.repo_id, self.asset_id)
    }

    /// 结果列表里行的键。
    pub(crate) fn key(row: &HitRow) -> String {
        row.node_key.clone()
    }
}

/// 搜索面板的信号。句柄是 `Copy` 的 id，值在建它的作用域里。
#[derive(Clone, Copy)]
pub(crate) struct SearchPanelSignals {
    pub(crate) head: Signal<SearchHead>,
    pub(crate) status: Signal<SearchStatus>,
    pub(crate) hits: Store<Vec<HitRow>>,
}

impl SearchPanelSignals {
    /// 空的信号，进路由之前由同步写入第一份投影。
    pub(crate) fn new() -> Self {
        Self {
            head: signal(SearchHead::default()),
            status: signal(SearchStatus::default()),
            hits: store(Vec::new()),
        }
    }

    /// 写入投影，只写变了的。结果行按键写差异：留下的行节点不动，只有内容变了的行字段重写。
    pub(crate) fn write(&self, view: SearchPanelView) {
        self.head.try_set_if_changed(view.head);
        self.status.try_set_if_changed(view.status);
        sync_rows(self.hits, HitRow::key, view.hits);
    }
}

#[cfg(test)]
mod tests {
    use super::{HIT_BATCH, SearchPanelView};
    use crate::shell::{
        InspectEffect, InspectMessage, SearchPage, SearchRow, ShellMessage, ShellViewModel,
        acceptance_scene,
    };

    fn scene(name: &str) -> crate::shell::ShellViewModel {
        acceptance_scene(name)
    }

    #[test]
    fn projection_follows_results_and_states() {
        let model = scene("search-results");
        let view = SearchPanelView::project(&model);
        assert_eq!(view.head.title, "1 个文件");
        assert_eq!(view.head.summary, "全部资源库 · 「封面」");
        assert!(view.head.can_save && view.head.more.is_empty());
        assert!(view.status.listed && view.status.empty.is_none() && view.status.error.is_empty());
        assert_eq!(view.hits.len(), 1);
        let hit = &view.hits[0];
        assert_eq!(hit.detail, "默认资源库 / cover.png");
        let chips = hit
            .chips
            .iter()
            .map(|chip| chip.text.as_str())
            .collect::<Vec<_>>();
        assert_eq!(chips, ["封面", "参考", "横版", "4 星"]);
        assert_eq!(hit.fields[0].text, "红色", "认出是图片，颜色是一列字段");
        assert_eq!(SearchPanelView::project(&model), view, "同一状态的投影相等");

        let empty = SearchPanelView::project(&scene("search-empty"));
        assert!(!empty.status.listed && empty.hits.is_empty());
        assert_eq!(
            empty.status.empty.as_ref().map(|(title, _)| title.as_str()),
            Some("没有匹配的文件")
        );
    }

    /// 没有资源库：空状态写没有资源库时的标题和说明，不写出仓库、命中或查询。
    #[test]
    fn search_no_library_uses_the_empty_copy() {
        let model = scene("search-no-library");
        assert!(
            model.workspace.repositories.is_empty(),
            "场景里不该有资源库"
        );
        assert!(model.inspect.criteria.is_empty() && model.inspect.results.is_empty());
        assert!(!model.inspect.searched && !model.inspect.searching);
        let view = SearchPanelView::project(&model);
        assert_eq!(view.head.title, "搜索结果");
        assert!(view.head.summary.is_empty() && !view.head.can_save);
        assert!(!view.status.listed && view.hits.is_empty() && view.status.error.is_empty());
        assert_eq!(
            view.status
                .empty
                .as_ref()
                .map(|(title, message)| (title.as_str(), message.as_str())),
            Some((
                "还没有可搜索的资源库",
                "先在资源库页面添加一个仓库，再执行跨仓库搜索。"
            ))
        );
    }

    /// 结果多时先取一段，点「再显示」接着取，标题一直写总数。
    #[test]
    fn long_results_are_fetched_in_batches() {
        let mut model = scene("search-results");
        let row = model.inspect.results[0].clone();
        let page = |from: usize| SearchPage {
            seed: Some(9),
            rows: (from..450.min(from + HIT_BATCH))
                .map(|index| SearchRow {
                    asset_id: format!("asset-{index}"),
                    path: format!("{index}.png"),
                    ..row.clone()
                })
                .collect(),
            total: 450,
            kind: None,
        };
        let asked = |model: &mut ShellViewModel| {
            let effects = model.inspect.take_effects().into_iter();
            let mut asked = effects.filter_map(|effect| match effect {
                InspectEffect::Search {
                    generation,
                    request,
                } => {
                    let seed = (request.offset > 0).then_some(9);
                    assert_eq!(request.seed, seed, "接着上一段的种子取");
                    Some((generation, request.offset, request.limit))
                }
                _ => None,
            });
            asked.next()
        };
        let answer = |model: &mut ShellViewModel, generation, result| {
            let message = InspectMessage::SearchFinished { generation, result };
            model.reduce(ShellMessage::Inspect(message));
        };
        model.inspect.search_ui.everywhere = true;
        model.reduce(ShellMessage::Inspect(InspectMessage::RunSearch));
        let (generation, offset, limit) = asked(&mut model).expect("search");
        assert_eq!((offset, limit), (0, Some(HIT_BATCH)));
        answer(&mut model, generation, Ok(page(0)));
        let view = SearchPanelView::project(&model);
        assert_eq!(view.hits.len(), 200);
        assert_eq!(view.head.title, "450 个文件", "标题写总数");
        assert_eq!(view.head.more, "再显示 200 个（还有 250 个）");
        for from in [200, 400] {
            model.reduce(ShellMessage::Inspect(InspectMessage::ShowMoreHits));
            let (generation, offset, _) = asked(&mut model).expect("next page");
            assert_eq!(offset, from);
            model.reduce(ShellMessage::Inspect(InspectMessage::ShowMoreHits));
            assert!(asked(&mut model).is_none(), "一次只取一段");
            assert!(SearchPanelView::project(&model).status.listed);
            answer(&mut model, generation, Ok(page(from)));
        }
        let view = SearchPanelView::project(&model);
        assert_eq!((view.hits.len(), view.head.more.as_str()), (450, ""));
        assert_eq!(view.head.title, "450 个文件");
    }

    /// 没有素材 id 的结果按路径做键，同一仓库的几条不会撞键。
    #[test]
    fn hits_without_an_asset_id_are_keyed_by_path() {
        let mut model = scene("search-results");
        let mut first = model.inspect.results[0].clone();
        first.asset_id.clear();
        let mut second = first.clone();
        second.path = "notes/page.pdf".into();
        model.inspect.results = vec![first, second];
        let view = SearchPanelView::project(&model);
        assert_ne!(view.hits[0].node_key, view.hits[1].node_key);
        assert!(
            view.hits.iter().all(|hit| !hit.node_key.contains('/')),
            "键里不能有路径分隔符"
        );
    }
}
