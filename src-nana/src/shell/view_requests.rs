//! ViewModel 向视图要的一次性动作：焦点放进全局搜索框、键盘移动选择以后把那一行露出来并聚焦。
//!
//! 这两件事都要等布局：每帧刷新以后看请求序号有没有变。目标行还没建出来（虚拟列表）时先把列表滚到
//! 它的位置，下一帧建好了再聚焦；试过几帧还找不到就作罢。

use nana_ui::runtime::{
    Entity, RuntimeDocument, ScrollOffset, ScrollView, StableNodeId, component_descriptors,
};

use super::ShellViewModel;

/// 目标行最多等几帧。滚到位以后下一帧就会建出来，多留两帧给跨段的估算误差。
const REVEAL_FRAMES: u8 = 4;

/// 已经照办到第几次。
#[derive(Clone, Debug, Default)]
pub(super) struct ViewRequests {
    search_focus: u64,
    reveal: u64,
    /// 还要等几帧；为 0 时没有在等的行。
    waiting: u8,
}

impl ViewRequests {
    /// 一帧刷新以后照办还没办的请求。改了焦点或滚动时返回真，调用方再画一帧。
    pub(super) fn settle(
        &mut self,
        document: &mut RuntimeDocument,
        model: &ShellViewModel,
    ) -> bool {
        let mut changed = false;
        if self.search_focus != model.commands.search_focus {
            self.search_focus = model.commands.search_focus;
            changed |= focus_search(document);
        }
        if self.reveal != model.files.reveal_seq() {
            self.reveal = model.files.reveal_seq();
            self.waiting = REVEAL_FRAMES;
        }
        if self.waiting > 0 {
            changed |= self.reveal_row(document, model);
        }
        changed
    }

    fn reveal_row(&mut self, document: &mut RuntimeDocument, model: &ShellViewModel) -> bool {
        self.waiting -= 1;
        let Some(path) = model.files.primary_path() else {
            self.waiting = 0;
            return false;
        };
        let card = super::pointer_gesture::cards(document)
            .into_iter()
            .find(|(_, item, _)| item == path)
            .map(|(id, _, _)| id);
        if let Some(card) = card {
            self.waiting = 0;
            // 聚焦时框架把卡片滚进视口。
            return focus(document, card, "选中的文件卡片");
        }
        let Some((scroll, y)) = super::pointer_gesture::row_offset(model, document, path) else {
            return false;
        };
        let offset = ScrollOffset { x: 0.0, y };
        match document
            .context_mut()
            .scroll_to(Entity::<ScrollView>::from_stable_id(scroll), offset)
        {
            Ok(moved) => moved,
            Err(error) => {
                eprintln!("Nana 滚到选中的文件失败：{error}");
                false
            }
        }
    }
}

fn focus_search(document: &mut RuntimeDocument) -> bool {
    let context = document.context();
    let input = context
        .world()
        .nodes_of_component(
            document.document(),
            component_descriptors::TEXT_INPUT.type_id,
        )
        .find(|id| {
            context
                .assembly_path(*id)
                .is_some_and(|path| path.rsplit('/').next() == Some("global-search"))
        });
    match input {
        Some(input) => focus(document, input, "全局搜索框"),
        None => {
            eprintln!("Nana 找不到全局搜索框，焦点不动");
            false
        }
    }
}

fn focus(document: &mut RuntimeDocument, node: StableNodeId, what: &str) -> bool {
    let document_id = document.document();
    match document.context_mut().focus_node(document_id, node) {
        Ok(moved) => moved,
        Err(error) => {
            eprintln!("Nana 焦点放不进{what}：{error}");
            false
        }
    }
}
