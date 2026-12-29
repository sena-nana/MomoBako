//! ViewModel 向视图要的一次性动作：焦点放进全局搜索框、键盘移动选择以后把那一行露出来并聚焦、
//! 预览换了成员时把同组列表滚到它。
//!
//! 这几件事都要等布局：每帧刷新以后看请求序号有没有变。目标行还没建出来（虚拟列表）时先把列表滚到
//! 它的位置，下一帧建好了再聚焦；试过几帧还找不到就作罢。

use nana_ui::runtime::{Entity, RuntimeDocument, ScrollOffset, ScrollView, StableNodeId};

use super::ShellViewModel;

/// 目标行最多等几帧。滚到位以后下一帧就会建出来，多留两帧给跨段的估算误差。
const REVEAL_FRAMES: u8 = 4;
/// 连着往下读的那一列最多主动等几帧；再往后跟着别的刷新接着看，不自己空转。
const STRIP_FRAMES: u8 = 8;

/// 已经照办到第几次。
#[derive(Clone, Debug, Default)]
pub(super) struct ViewRequests {
    search_focus: u64,
    search_blur: u64,
    /// 新建的合集等着改名，第几次。
    collection_name: u64,
    /// 打开「放进合集」以后等着打字，第几次。
    collection_find: u64,
    reveal: u64,
    /// 还要等几帧；为 0 时没有在等的行。
    waiting: u8,
    /// 同组列表已经滚到过的成员。
    member: Option<String>,
    /// 同组列表的滚动区和它滚到的位置。换成员时整页正文重建，新的滚动区从这个位置接着。
    member_scroll: Option<(StableNodeId, f32)>,
    /// 连着往下读的那一列滚到位的最后一次要求。
    read: u64,
    /// 正在等哪一次要求的那一列排好，还等几帧。
    strip: (u64, u8),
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
            changed |= focus_input(document, "global-search", "全局搜索框");
        }
        if self.search_blur != model.commands.search_blur {
            self.search_blur = model.commands.search_blur;
            changed |= leave_search(document);
        }
        if self.collection_name != model.collections.heading.name_focus {
            self.collection_name = model.collections.heading.name_focus;
            changed |= focus_input(
                document,
                super::files_view::place_heading::NAME_KEY,
                "合集的名字",
            );
        }
        if self.collection_find != model.collections.picker.focus {
            self.collection_find = model.collections.picker.focus;
            let key = super::files_view::in_collections::FIND_KEY;
            changed |= focus_input(document, key, "找合集的输入框");
        }
        if self.reveal != model.files.reveal_seq() {
            self.reveal = model.files.reveal_seq();
            self.waiting = REVEAL_FRAMES;
        }
        changed |= self.place_strip(document, model);
        if self.waiting > 0 {
            changed |= self.reveal_row(document, model);
        }
        if self.member.as_deref() != super::group_list::current_member(model) {
            changed |= self.reveal_member(document, model);
        } else if let Some((scroll, top)) = &mut self.member_scroll
            && let Some(offset) = document.context().world().scroll_offset(*scroll)
        {
            *top = offset.y;
        }
        changed
    }

    /// 连着往下读的那一列已经照办到第几次要求。
    pub(super) fn read_done(&self) -> u64 {
        self.read
    }

    /// 连着往下读的那一列滚到要求的地方。内容还没排到那么高时下一帧再滚。
    fn place_strip(&mut self, document: &mut RuntimeDocument, model: &ShellViewModel) -> bool {
        let Some(target) = super::read_page::scroll_target(model) else {
            return false;
        };
        if target.seq == self.read {
            return false;
        }
        let world = document.context().world();
        let strip = super::read_page::strip_node(document, target.key).filter(|id| {
            let laid = world.scroll_metrics(*id);
            laid.is_some_and(|laid| (laid.content_height - target.total).abs() < 2.0)
        });
        let Some(strip) = strip else {
            if self.strip.0 != target.seq {
                self.strip = (target.seq, STRIP_FRAMES);
            }
            let waits = self.strip.1 > 0;
            self.strip.1 = self.strip.1.saturating_sub(1);
            return waits;
        };
        self.read = target.seq;
        scroll_to(document, strip, target.y)
    }

    /// 正在预览的成员不在同组列表的视口里就滚过去，上面留两行看得到前几项。
    fn reveal_member(&mut self, document: &mut RuntimeDocument, model: &ShellViewModel) -> bool {
        if super::work_page::shown(model) {
            return self.reveal_track(document, model);
        }
        if super::media_page::medium(model).is_some() {
            return self.reveal_picture(document, model);
        }
        let Some((y, height)) = super::group_list::current_offset(model) else {
            self.member = None;
            self.member_scroll = None;
            return false;
        };
        let context = document.context();
        let world = context.world();
        let scroll = world
            .nodes_of_component(document.document(), crate::component_type::<ScrollView>())
            .find(|id| {
                context
                    .assembly_path(*id)
                    .is_some_and(|path| path.ends_with("/group-list-scroll"))
            });
        // 列表还没建出来或没排版，下一帧再看。
        let Some((scroll, view)) = scroll.and_then(|id| Some((id, world.layout_box(id)?))) else {
            return false;
        };
        if view.height <= 0.0 {
            return false;
        }
        self.member = super::group_list::current_member(model).map(str::to_string);
        // 视口矮的时候少留，当前这一行要整行露出来。
        let above = ((view.height / height).floor() - 1.0).clamp(0.0, 2.0);
        let top = self.member_scroll.map_or(0.0, |(_, top)| top);
        let top = if y >= top && y + height <= top + view.height {
            top
        } else {
            (y - height * above).max(0.0)
        };
        self.member_scroll = Some((scroll, top));
        scroll_to(document, scroll, top)
    }

    /// 作品页的曲目和封面在同一个滚动区里。当前这一轨是展开的一行，比别的高，按它自己的布局盒量；
    /// 已经整行看得见时不动。
    fn reveal_track(&mut self, document: &mut RuntimeDocument, model: &ShellViewModel) -> bool {
        self.member_scroll = None;
        let context = document.context();
        let world = context.world();
        let (mut scroll, mut row) = (None, None);
        for id in world.document_order(document.document()) {
            let Some(path) = context.assembly_path(id) else {
                continue;
            };
            let key = path.rsplit('/').next().unwrap_or_default();
            if key.starts_with(super::work_page::SCROLL) {
                scroll = Some(id);
            } else if key == super::work_page::CURRENT {
                row = Some(id);
            }
        }
        let measured = scroll.zip(row).and_then(|(scroll, row)| {
            let (view, body) = (world.layout_box(scroll)?, world.layout_box(row)?);
            let offset = world.scroll_offset(scroll).unwrap_or_default().y;
            (view.height > 0.0 && body.height > 0.0).then_some((scroll, view, body, offset))
        });
        // 还没排版，下一帧再看。
        let Some((scroll, view, body, offset)) = measured else {
            return false;
        };
        self.member = super::group_list::current_member(model).map(str::to_string);
        let line = super::work_page::ROW;
        let (top, bottom) = (body.y - view.y - line, body.y - view.y + body.height);
        if top >= offset && bottom <= offset + view.height {
            return false;
        }
        scroll_to(document, scroll, (top - line * 2.0).max(0.0))
    }

    /// 视频页换了一集：滚回顶上看画面。还没排版时下一帧再来。
    fn reveal_picture(&mut self, document: &mut RuntimeDocument, model: &ShellViewModel) -> bool {
        self.member_scroll = None;
        let context = document.context();
        let scroll = context
            .world()
            .nodes_of_component(document.document(), crate::component_type::<ScrollView>())
            .find(|id| {
                context.assembly_path(*id).is_some_and(|path| {
                    let key = path.rsplit('/').next().unwrap_or_default();
                    key.starts_with(super::media_page::SCROLL)
                })
            });
        let Some(scroll) = scroll else {
            return false;
        };
        self.member = super::group_list::current_member(model).map(str::to_string);
        scroll_to(document, scroll, 0.0)
    }

    fn reveal_row(&mut self, document: &mut RuntimeDocument, model: &ShellViewModel) -> bool {
        self.waiting -= 1;
        if let Some(group) = model.library_views.primary_group() {
            return self.reveal_group(document, model, &group.group_id);
        }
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
        scroll_to(document, scroll, y)
    }

    /// 封面视图选中的一组：建出来的直接聚焦，还没建出来的先滚过去，下一帧再聚焦。
    fn reveal_group(
        &mut self,
        document: &mut RuntimeDocument,
        model: &ShellViewModel,
        group_id: &str,
    ) -> bool {
        let find = |component, matches: &dyn Fn(&str) -> bool| {
            let context = document.context();
            context
                .world()
                .nodes_of_component(document.document(), component)
                .find(|id| {
                    context
                        .assembly_path(*id)
                        .is_some_and(|path| path.rsplit('/').next().is_some_and(matches))
                })
        };
        let key = super::files_view::group_card_key(group_id);
        if let Some(card) = find(
            crate::component_type::<nana_ui::runtime::ListItem>(),
            &|part| part == key,
        ) {
            self.waiting = 0;
            return focus(document, card, "选中的一组");
        }
        let Some(scroll) = files_scroll(document) else {
            return false;
        };
        let slot = super::files_view::group_slots(model)
            .into_iter()
            .find(|slot| slot.path == group_id);
        slot.is_some_and(|slot| scroll_to(document, scroll, slot.y))
    }
}

/// 文件列表的滚动区。列表在读取、预览藏着列表时也可能没有。
pub(super) fn files_scroll(document: &RuntimeDocument) -> Option<StableNodeId> {
    let context = document.context();
    context
        .world()
        .nodes_of_component(document.document(), crate::component_type::<ScrollView>())
        .find(|id| {
            context.assembly_path(*id).is_some_and(|path| {
                path.rsplit('/')
                    .next()
                    .is_some_and(|key| key.starts_with("files-scroll-"))
            })
        })
}

pub(super) fn scroll_to(document: &mut RuntimeDocument, scroll: StableNodeId, y: f32) -> bool {
    match document.context_mut().scroll_to(
        Entity::<ScrollView>::from_stable_id(scroll),
        ScrollOffset { x: 0.0, y },
    ) {
        Ok(moved) => moved,
        Err(error) => {
            eprintln!("Nana 滚到选中项失败：{error}");
            false
        }
    }
}

/// 焦点放进键是 `key` 的输入框。
fn focus_input(document: &mut RuntimeDocument, key: &str, what: &str) -> bool {
    let context = document.context();
    let input = context
        .world()
        .nodes_of_component(
            document.document(),
            crate::component_type::<nana_ui::runtime::TextInput>(),
        )
        .find(|id| {
            context
                .assembly_path(*id)
                .is_some_and(|path| path.rsplit('/').next() == Some(key))
        });
    match input {
        Some(input) => focus(document, input, what),
        None => {
            eprintln!("Nana 找不到{what}，焦点不动");
            false
        }
    }
}

/// 搜索框收起以后焦点还在里面时放掉，方向键和 Enter 才轮到结果。
fn leave_search(document: &mut RuntimeDocument) -> bool {
    let context = document.context();
    let document_id = document.document();
    let inside = context
        .world()
        .focused(document_id)
        .and_then(|node| context.assembly_path(node))
        .is_some_and(|path| path.split('/').any(|part| part == super::finder_view::KEY));
    if !inside {
        return false;
    }
    match document.context_mut().clear_focus(document_id) {
        Ok(moved) => moved,
        Err(error) => {
            eprintln!("Nana 焦点离不开搜索框：{error}");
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
