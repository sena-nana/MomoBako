//! 壳层视图的测试支撑，只在测试里编译。
//!
//! 挂一棵和生产窗口相同的壳层，装上设置里的外观（主题模式、圆角和 MomoBako 的控件度量）；
//! 归约消息后按生产 `update` 末尾那一步同步视图，按生产 `prepare` 跑准备帧；按无障碍名找节点，往聚焦的输入框注入输入法预编辑，读响应式计数和视图的同步计数，
//! 并把增量更新后的文档和同一 ViewModel 新挂的文档逐个节点比对（无障碍树、组装路径、状态和整份样式）。

use std::collections::HashMap;
use std::time::Duration;

use nana_ui::runtime::view::{ReactiveStats, reactive_stats};
use nana_ui::runtime::{
    AccessibilityNode, AccessibilityRole, DocumentId, Entity, LayoutViewport, MenuSurfaceVisual,
    RuntimeDocument, ScrollOffset, ScrollView, StableNodeId, UiWorld,
};
use nana_ui::{ApplicationWindow, CompositionInput, HeadlessInput, NanaTextShaper};

use super::view_host::ViewStats;
use super::{ShellMessage, ShellView, ShellViewModel};

/// 一扇无头窗口里的生产壳层。`model` 是唯一状态源，视图只从它同步。
pub(crate) struct ShellHarness {
    pub model: ShellViewModel,
    pub window: ApplicationWindow,
    view: ShellView,
    input: HeadlessInput,
    shaper: NanaTextShaper,
    viewport: LayoutViewport,
    /// 按 Escape 之前已经排着的消息：不算这次按键发的，留给下一次 [`Self::take_messages`]。
    held: Vec<ShellMessage>,
    /// 看图从指针和滚轮里认出来的消息，排在控件发的后面。
    routed: Vec<ShellMessage>,
}

impl ShellHarness {
    /// 按 1200×800 挂载并布局一次。
    pub fn mount(model: ShellViewModel) -> Self {
        Self::mount_at(model, 1200.0, 800.0)
    }

    /// 按给定视口挂载。ViewModel 先记下窗口宽，和宿主报告 `Ready` 时一样。
    pub fn mount_at(mut model: ShellViewModel, width: f32, height: f32) -> Self {
        model.set_viewport_width(width);
        model.surface_dirty = false;
        let mut window = ApplicationWindow::new();
        window.document = RuntimeDocument::new(DocumentId::new(1).expect("文档编号"));
        install_appearance(&mut window.document, &model);
        let view = ShellView::mount(&mut window.document, &model).expect("挂载生产壳层");
        let document_id = window.document.document();
        let input = HeadlessInput::bind(window.document.context_mut(), document_id);
        let mut harness = Self {
            model,
            window,
            view,
            input,
            shaper: NanaTextShaper::default(),
            viewport: LayoutViewport::new(width, height),
            held: Vec::new(),
            routed: Vec::new(),
        };
        harness.flush();
        harness
    }

    pub fn document(&self) -> &RuntimeDocument {
        &self.window.document
    }

    /// 归约一条消息，再整体同步视图（生产 `update` 末尾那一步）。
    pub fn apply(&mut self, message: ShellMessage) {
        self.model.reduce(message);
        self.sync();
    }

    /// 把视图整体同步到当前 ViewModel，不刷新绑定、不布局。和生产一样，同步前先把归约以外写下的失败收进状态区。
    pub fn sync(&mut self) {
        self.model.observe_failures();
        self.view
            .sync(&mut self.window.document, &self.model)
            .expect("同步壳层");
        self.model.surface_dirty = false;
    }

    /// 照生产的一帧：NanaUI 的动画时钟先走一步（侧栏收起展开、淡入淡出这些由它推进），再跑 `prepare`
    /// （计时器和播放时钟、进度条填充、指针、同步），最后刷新布局。一帧按 16ms 算。
    pub fn frame(&mut self) {
        self.frame_with(crate::frame_clock::FrameStep::millis(16));
    }

    /// 同 [`Self::frame`]，步长由调用方给，按帧时钟模拟不同帧率时用。
    pub fn frame_with(&mut self, step: crate::frame_clock::FrameStep) {
        let context = self.window.document.context_mut();
        let now = context.animation_now() + Duration::from_millis(step.motion_ms);
        context.advance_animations(now);
        super::poll_timers(&mut self.model, step);
        crate::window_host::prepare_motion(
            &mut self.model,
            Some(&mut self.view),
            &mut self.window,
            step,
        );
        self.flush();
    }

    /// 照生产的 `prepare` 准备下一帧，用真的应用状态：排下的事由 `hand_over` 当场取走。不布局。
    pub fn prepare(mut self, hand_over: impl FnOnce(&mut crate::MomoBakoApplication)) {
        let mut app = crate::MomoBakoApplication {
            shell: self.model,
            view: Some(self.view),
            ..crate::MomoBakoApplication::default()
        };
        let step = crate::frame_clock::FrameStep::millis(16);
        crate::window_host::prepare_shell(&mut app, &mut self.window, step, hand_over);
    }

    /// 产品里每帧准备时读连着往下读的那一列滚到了哪，见 `read_page/scroll.rs`。
    pub fn follow_book(&mut self) {
        let done = self.view.read_scrolled();
        if let Some(message) =
            super::read_page::follow(&mut self.model, &self.window.document, done)
        {
            self.apply(message);
        }
    }

    /// 跑一帧：刷新绑定、排版、布局，再照生产画完一帧以后（`presented`）那样补还焦点。
    pub fn flush(&mut self) {
        self.lay_out();
        // 补还时动了焦点或滚动，和生产一样再画一帧，点按才落在滚过以后的位置上。
        if self
            .view
            .settle_focus(&mut self.window.document, &self.model)
        {
            self.lay_out();
        }
    }

    fn lay_out(&mut self) {
        self.window
            .document
            .flush(self.viewport, &mut self.shaper)
            .expect("布局");
    }

    /// 视图的同步计数。
    pub fn view_stats(&self) -> ViewStats {
        self.view.stats()
    }

    /// 当前文档的无障碍树。
    pub fn nodes(&self) -> Vec<AccessibilityNode> {
        self.document()
            .context()
            .world()
            .project_accessibility_in_viewport(self.document().document())
    }

    /// 无障碍名正好是 `label` 的第一个节点。
    pub fn node(&self, label: &str) -> StableNodeId {
        self.find(label)
            .unwrap_or_else(|| panic!("没有无障碍名为 {label} 的节点"))
    }

    /// 无障碍名正好是 `label` 的第一个节点，没有时为 `None`。
    pub fn find(&self, label: &str) -> Option<StableNodeId> {
        self.nodes()
            .into_iter()
            .find(|node| node.label.as_deref() == Some(label))
            .map(|node| node.id)
    }

    /// 无障碍名正好是 `label` 的第一个节点读出的值，例如空状态的说明；没有这个节点或没有值时为 `None`。
    pub fn spoken_value(&self, label: &str) -> Option<String> {
        self.nodes()
            .into_iter()
            .find(|node| node.label.as_deref() == Some(label))
            .and_then(|node| node.value.map(|value| value.to_string()))
    }

    /// 无障碍名是 `label` 的输入框。
    pub fn input(&self, label: &str) -> StableNodeId {
        self.nodes()
            .into_iter()
            .find(|node| {
                node.role == AccessibilityRole::TextInput && node.label.as_deref() == Some(label)
            })
            .unwrap_or_else(|| panic!("没有名为 {label} 的输入框"))
            .id
    }

    /// 输入框当前的文字（不含预编辑）。
    pub fn value(&self, id: StableNodeId) -> String {
        self.document()
            .context()
            .world()
            .text_input(id)
            .map(|input| input.value.to_string())
            .unwrap_or_else(|| panic!("节点 {} 不是输入框", id.get()))
    }

    /// 文档焦点。
    pub fn focused(&self) -> Option<StableNodeId> {
        self.document()
            .context()
            .world()
            .focused(self.document().document())
    }

    /// 焦点所在控件的无障碍名。
    pub fn focused_label(&self) -> Option<String> {
        let id = self.focused()?;
        self.nodes()
            .into_iter()
            .find(|node| node.id == id)
            .and_then(|node| node.label.map(|label| label.to_string()))
    }

    /// 归约这些消息，每条归约后同步；同步里挪焦点又发的消息（分组展开）照生产下一帧那样接着归约，
    /// 最多四轮，最后刷新一帧。
    pub fn settle(&mut self, messages: Vec<ShellMessage>) {
        let mut pending = messages;
        for _ in 0..4 {
            if pending.is_empty() {
                break;
            }
            for message in pending {
                self.apply(message);
            }
            pending = self.take_messages();
        }
        self.flush();
    }

    /// 在现在的焦点上按一下 `key`，归约发出的消息（见 [`Self::settle`]）。
    pub fn press_key(&mut self, key: &'static str) {
        let messages = self.key_messages(key);
        self.settle(messages);
    }

    /// 点一下无障碍名是 `label` 的第一个控件，归约发出的消息。
    pub fn click_label(&mut self, label: &str) {
        let (x, y) = self.center(self.node(label));
        let messages = self.click_messages(x, y);
        self.settle(messages);
    }

    /// 右键一下 `id` 的中心，归约发出的消息。
    pub fn right_click(&mut self, id: StableNodeId) {
        let (x, y) = self.center(id);
        let messages = self.secondary_click_messages(x, y);
        self.settle(messages);
    }

    /// 把焦点放到 `id` 上。
    pub fn focus(&mut self, id: StableNodeId) {
        let document_id = self.window.document.document();
        self.window
            .document
            .context_mut()
            .focus_node(document_id, id)
            .expect("聚焦");
    }

    /// 在聚焦的输入框上开始（或继续）组合输入，预编辑是 `preedit`，光标在末尾。
    pub fn compose(&mut self, preedit: &str) {
        let composing = self.focused().and_then(|id| self.preedit(id)).is_some();
        if !composing {
            self.route(CompositionInput::Start);
        }
        let end = preedit.len();
        self.route(CompositionInput::Update {
            text: preedit.into(),
            selection: Some((end, end)),
        });
    }

    /// 提交组合输入并结束。
    pub fn commit(&mut self, text: &str) {
        self.route(CompositionInput::Commit(text.into()));
        self.route(CompositionInput::End);
    }

    /// 往聚焦的输入框里直接提交文字，像键盘打字一样。发出的消息留在队列里，由调用方决定何时归约。
    pub fn type_text(&mut self, text: &str) {
        self.input
            .text(self.window.document.context_mut(), text)
            .expect("输入文字");
    }

    /// 不提交，直接结束组合输入（输入法取消）。
    pub fn cancel_composition(&mut self) {
        self.route(CompositionInput::End);
    }

    /// 浮层和主区内容的根节点。
    pub fn content_roots(&self) -> (Option<StableNodeId>, Option<StableNodeId>) {
        self.view.content_roots()
    }

    /// 侧栏内容的根节点。
    pub fn sidebar_root(&self) -> Option<StableNodeId> {
        self.view.sidebar_root()
    }

    /// 键路径最后一段是 `key` 的第一个节点（按文档顺序）。
    pub fn keyed(&self, key: &str) -> Option<StableNodeId> {
        let context = self.document().context();
        context
            .world()
            .document_order(self.document().document())
            .into_iter()
            .find(|id| {
                context
                    .assembly_path(*id)
                    .is_some_and(|path| path.rsplit('/').next() == Some(key))
            })
    }

    /// 把键以 `prefix` 开头的滚动区滚回顶上。
    pub fn scroll_to_top(&mut self, prefix: &str) {
        let document = self.document();
        let order = document
            .context()
            .world()
            .document_order(document.document());
        let context = self.window.document.context_mut();
        let scroll = order
            .into_iter()
            .find(|id| {
                context.assembly_path(*id).is_some_and(|path| {
                    path.rsplit('/')
                        .next()
                        .is_some_and(|key| key.starts_with(prefix))
                })
            })
            .unwrap_or_else(|| panic!("没有滚动区 {prefix}"));
        context
            .scroll_to(
                Entity::<ScrollView>::from_stable_id(scroll),
                ScrollOffset::default(),
            )
            .expect("滚回顶上");
        self.flush();
    }

    /// 键路径里带 `key` 的第一个输入框（按无障碍树的顺序），找某一块里的输入框用。
    pub fn input_within(&self, key: &str) -> StableNodeId {
        let context = self.document().context();
        self.nodes()
            .into_iter()
            .filter(|node| node.role == AccessibilityRole::TextInput)
            .find(|node| {
                context
                    .assembly_path(node.id)
                    .is_some_and(|path| path.contains(key))
            })
            .unwrap_or_else(|| panic!("{key} 里没有输入框"))
            .id
    }

    /// 主区路由容器里现在的分支根节点。
    pub fn route_branch(&self) -> Vec<StableNodeId> {
        let container = self.keyed("primary-route").expect("主区路由容器");
        self.document()
            .context()
            .world()
            .node(container)
            .map(|node| node.children.to_vec())
            .unwrap_or_default()
    }

    /// 按一下 Escape：先经运行时路由（控件自己处理掉的会标 `prevent_default`，激活的对话框在这时
    /// 发关闭请求），再照生产 `input_event` 走全局 Escape。路由时发出的消息先归约、全局 Escape 的
    /// 后归约，和生产的先后一样，每条归约后同步，最后刷新一帧。返回是否发了消息。
    pub fn press_escape(&mut self) -> bool {
        let messages = self.escape_messages();
        let sent = !messages.is_empty();
        for message in messages {
            self.apply(message);
        }
        self.flush();
        sent
    }

    /// 按一下 Escape，返回这次按键发出的消息（路由时控件发的在前，全局 Escape 的在后），不归约。
    pub fn escape_messages(&mut self) -> Vec<ShellMessage> {
        let escape = nana_ui::KeyInput {
            physical: nana_ui_platform::PhysicalKey("Escape".into()),
            logical: nana_ui_platform::LogicalKey("Escape".into()),
            state: nana_ui::KeyState::Pressed,
            repeat: false,
            modifiers: nana_ui::InputModifiers::default(),
        };
        let payload = nana_ui::InputPayload::Key(escape.clone());
        // 之前排着的消息不算这次按键发的，留给调用方下一次取。
        let earlier = self.take_messages();
        self.held = earlier;
        let outcome = self
            .input
            .press(self.window.document.context_mut(), escape, None, None)
            .expect("Escape");
        crate::window_host::note_modifiers(&mut self.model, &payload);
        let mut messages = self.queued();
        messages.extend(crate::window_host::escape_message(
            &self.model,
            &payload,
            outcome.disposition().prevent_default,
        ));
        messages
    }

    /// 在 `(x, y)` 按下再松开主键，返回这次点击发出的消息，不归约。之前排着的消息留给调用方。
    pub fn click_messages(&mut self, x: f32, y: f32) -> Vec<ShellMessage> {
        self.click_with(x, y, nana_ui::InputModifiers::default())
    }

    /// 按着 `modifiers` 在 `(x, y)` 点一下，返回这次点击发出的消息，不归约。之前排着的消息留给调用方。
    pub fn click_with(
        &mut self,
        x: f32,
        y: f32,
        modifiers: nana_ui::InputModifiers,
    ) -> Vec<ShellMessage> {
        let earlier = self.take_messages();
        self.held = earlier;
        self.pointer(nana_ui::PointerPhase::Down, x, y, modifiers);
        self.pointer(nana_ui::PointerPhase::Up, x, y, modifiers);
        self.queued()
    }

    /// 按着 `modifiers` 路由一个主键指针事件，再照生产 `input_event` 记下修饰键：消息归约时读到的
    /// 是这一下按着的键。发出的消息留在队列里。
    pub fn pointer(
        &mut self,
        phase: nana_ui::PointerPhase,
        x: f32,
        y: f32,
        modifiers: nana_ui::InputModifiers,
    ) {
        let payload = nana_ui::InputPayload::Pointer(nana_ui::PointerInput {
            modifiers,
            ..nana_ui::PointerInput::mouse(phase, x, y)
        });
        self.input
            .route(self.window.document.context_mut(), payload.clone())
            .expect("指针");
        crate::window_host::note_modifiers(&mut self.model, &payload);
        super::note_routed_input(&mut self.model, &self.window.document, &payload);
        self.route_image_view(&payload);
    }

    /// 照生产 `input_event` 派发看图认出来的消息，留在队列里。
    fn route_image_view(&mut self, payload: &nana_ui::InputPayload) {
        let messages =
            super::image_view::note_input(&mut self.model, &self.window.document, payload);
        self.routed.extend(messages);
    }

    /// 在 `(x, y)` 按下再松开副键（右键），返回这次点击发出的消息，不归约。之前排着的消息留给调用方。
    pub fn secondary_click_messages(&mut self, x: f32, y: f32) -> Vec<ShellMessage> {
        let earlier = self.take_messages();
        self.held = earlier;
        for (phase, buttons) in [
            (nana_ui::PointerPhase::Down, 2),
            (nana_ui::PointerPhase::Up, 0),
        ] {
            let pointer = nana_ui::PointerInput {
                button: 2,
                buttons,
                is_primary: false,
                ..nana_ui::PointerInput::mouse(phase, x, y)
            };
            let payload = nana_ui::InputPayload::Pointer(pointer);
            self.input
                .route(self.window.document.context_mut(), payload.clone())
                .expect("右键");
            crate::window_host::note_modifiers(&mut self.model, &payload);
        }
        self.queued()
    }

    /// 在 `(x, y)` 滚一下滚轮，`delta_y` 按像素，负数往下滚。滚动后要 [`Self::frame`] 或 [`Self::flush`]
    /// 才会按新的视口建行、卸行。
    pub fn wheel(&mut self, x: f32, y: f32, delta_y: f32) {
        let pointer_id = nana_ui::PointerInput::mouse(nana_ui::PointerPhase::Move, x, y).pointer_id;
        let wheel = nana_ui::WheelInput {
            pointer_id,
            x,
            y,
            delta_x: 0.0,
            delta_y,
            unit: nana_ui::WheelUnit::Pixels,
            modifiers: nana_ui::InputModifiers::default(),
        };
        let payload = nana_ui::InputPayload::Wheel(wheel);
        self.input
            .route(self.window.document.context_mut(), payload.clone())
            .expect("滚轮");
        self.route_image_view(&payload);
    }

    /// 在 `from` 按下主键，分几步挪到 `to` 再松开，返回这次拖动发出的消息，不归约。之前排着的消息
    /// 留给调用方。
    pub fn drag_messages(&mut self, from: (f32, f32), to: (f32, f32)) -> Vec<ShellMessage> {
        const STEPS: usize = 6;
        let earlier = self.take_messages();
        self.held = earlier;
        let plain = nana_ui::InputModifiers::default();
        self.pointer(nana_ui::PointerPhase::Down, from.0, from.1, plain);
        for step in 1..=STEPS {
            let t = step as f32 / STEPS as f32;
            let (x, y) = (from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t);
            self.pointer(nana_ui::PointerPhase::Move, x, y, plain);
        }
        self.pointer(nana_ui::PointerPhase::Up, to.0, to.1, plain);
        self.queued()
    }

    /// 按一下名为 `key` 的键（例如 `"Enter"`），返回控件因此发出的消息，不归约，不走全局 Escape。
    pub fn key_messages(&mut self, key: &'static str) -> Vec<ShellMessage> {
        self.key_messages_with(key, nana_ui::InputModifiers::default())
    }

    /// 按着 `modifiers` 按一下名为 `key` 的键（例如 Shift+`"F10"`），同 [`Self::key_messages`]。
    pub fn key_messages_with(
        &mut self,
        key: &'static str,
        modifiers: nana_ui::InputModifiers,
    ) -> Vec<ShellMessage> {
        self.route_key(key, modifiers);
        self.queued()
    }

    /// 路由一个按键并记下修饰键，返回它的负载和控件有没有处理掉。之前排着的消息留给调用方。
    fn route_key(
        &mut self,
        key: &'static str,
        modifiers: nana_ui::InputModifiers,
    ) -> (nana_ui::InputPayload, bool) {
        let input = nana_ui::KeyInput {
            physical: nana_ui_platform::PhysicalKey(key.into()),
            logical: nana_ui_platform::LogicalKey(key.into()),
            state: nana_ui::KeyState::Pressed,
            repeat: false,
            modifiers,
        };
        let earlier = self.take_messages();
        self.held = earlier;
        let payload = nana_ui::InputPayload::Key(input.clone());
        let outcome = self
            .input
            .press(self.window.document.context_mut(), input, None, None)
            .expect("按键");
        crate::window_host::note_modifiers(&mut self.model, &payload);
        (payload, outcome.disposition().prevent_default)
    }

    /// 按着 `modifiers` 按一下 `key`，照生产 `input_event` 再走快捷键，归约发出的消息，然后多画几帧，
    /// 让露出选中行、放焦点这些请求照办。返回快捷键发了几条消息。
    pub fn shortcut(&mut self, key: &'static str, modifiers: nana_ui::InputModifiers) -> usize {
        let (payload, consumed) = self.route_key(key, modifiers);
        let mut messages = self.queued();
        let shortcuts = super::commands::shortcut_messages(
            &self.model,
            &self.window.document,
            &payload,
            consumed,
        );
        let count = shortcuts.len();
        messages.extend(shortcuts);
        self.settle(messages);
        for _ in 0..3 {
            self.flush();
        }
        count
    }

    /// 节点的布局盒中心。
    pub fn center(&self, id: StableNodeId) -> (f32, f32) {
        let bounds = self
            .document()
            .context()
            .world()
            .layout_box(id)
            .unwrap_or_else(|| panic!("节点 {} 没有布局盒", id.get()));
        (
            bounds.x + bounds.width / 2.0,
            bounds.y + bounds.height / 2.0,
        )
    }

    fn route(&mut self, composition: CompositionInput) {
        self.input
            .composition(self.window.document.context_mut(), composition)
            .expect("输入法事件");
    }

    /// 节点上非空的预编辑文字。
    pub fn preedit(&self, id: StableNodeId) -> Option<String> {
        self.document()
            .context()
            .world()
            .ime(id)
            .map(|ime| ime.text.to_string())
            .filter(|text| !text.is_empty())
    }

    /// 视图发给程序的消息，按发出顺序。
    pub fn take_messages(&mut self) -> Vec<ShellMessage> {
        let mut messages = std::mem::take(&mut self.held);
        messages.extend(self.queued());
        messages
    }

    /// 文档里排着的程序消息，和刚认出来的看图消息。
    fn queued(&mut self) -> Vec<ShellMessage> {
        self.window
            .document
            .context_mut()
            .take_program_messages()
            .into_iter()
            .map(|message| *message.downcast::<ShellMessage>().expect("壳层消息"))
            .chain(std::mem::take(&mut self.routed))
            .collect()
    }

    /// 本线程响应式运行时的计数。
    pub fn stats() -> ReactiveStats {
        reactive_stats()
    }

    /// 把开合动效走完：离屏没有帧时钟，换下的对话框停在退场开头、一直留在浮层层里。这里先刷新，让
    /// 同步写下的开合落到对话框上，再把动画推到放完，照生产准备帧的收尾卸掉放完退场的块，刷新一帧。
    pub fn finish_motion(&mut self) {
        self.flush();
        finish_animations(&mut self.window.document);
        self.view.settle_overlays(&mut self.window.document);
        // 侧栏收起的过渡走完以后，下一次准备帧换成主区独占。
        if self.view.stale(&self.window.document, &self.model) {
            self.sync();
        }
        self.view.settle_workspace(&mut self.window.document);
        self.flush();
    }

    /// 还有换下的对话框在放退场。
    pub fn overlay_leaving(&self) -> bool {
        self.view.overlay_leaving()
    }

    /// 增量同步后的文档和同一 ViewModel 新挂的文档逐个节点比较，每一步更新后都调：
    /// - 无障碍树：角色、名称、值和布局盒，管文字和排版；
    /// - 文档里每个节点（含不进无障碍树的容器）的组装路径、无障碍状态（禁用、选中、勾选、忙、无效）和
    ///   整份样式（含显隐、画笔和交互态的样式），管只绑在样式和状态上的字段。
    ///
    /// 滚动偏移、焦点和悬停这类运行时状态不比：新挂的文档在顶上、没有焦点。比之前两边的开合动效都
    /// 走完：换下的对话框放完退场才卸，新挂的文档里没有它。
    pub fn assert_same_as_fresh_mount(&mut self) {
        self.finish_motion();
        let mut fresh = RuntimeDocument::new(DocumentId::new(1).expect("文档编号"));
        install_appearance(&mut fresh, &self.model);
        let _view = ShellView::mount(&mut fresh, &self.model).expect("新挂对照文档");
        fresh
            .flush(self.viewport, &mut self.shaper)
            .expect("对照文档布局");
        finish_animations(&mut fresh);
        fresh
            .flush(self.viewport, &mut self.shaper)
            .expect("对照文档布局");
        let theirs = semantic_lines(
            &fresh
                .context()
                .world()
                .project_accessibility_in_viewport(fresh.document()),
        );
        assert_lines_match("无障碍树", &semantic_lines(&self.nodes()), &theirs);
        let ours = structure_lines(self.document());
        assert!(
            ours.iter().any(|line| line.contains("NodeStyle {")),
            "没有取到节点样式，结构比较不起作用"
        );
        assert_lines_match("组装路径、状态和样式", &ours, &structure_lines(&fresh));
    }
}

/// 和生产窗口一样，把设置里的外观（主题模式、圆角和 MomoBako 的控件度量）装进文档。
fn install_appearance(document: &mut RuntimeDocument, model: &ShellViewModel) {
    crate::appearance::install(
        document,
        crate::appearance::Appearance::from_shell(model, None),
    )
    .expect("装上设置里的外观");
}

/// 把文档里有尽头的动画推到放完：从最近的一个截止时刻再往后推两秒，开合动效（不到 200ms）都放完了，
/// 转圈这类循环动画照转。放完时框架接着做的收尾（清掉宿主的激活）也在推进里完成。
fn finish_animations(document: &mut RuntimeDocument) {
    let context = document.context_mut();
    for _ in 0..2 {
        let Some(deadline) = context.next_animation_deadline() else {
            return;
        };
        context.advance_animations(deadline + Duration::from_secs(2));
    }
}

/// 两份逐行描述一样；不一样时报出第一处不同的行，长行只截不同处前后一段。
fn assert_lines_match(what: &str, ours: &[String], theirs: &[String]) {
    if ours == theirs {
        return;
    }
    let first = ours
        .iter()
        .zip(theirs)
        .position(|(a, b)| a != b)
        .unwrap_or(ours.len().min(theirs.len()));
    let (a, b) = (
        ours.get(first).map_or("-", String::as_str),
        theirs.get(first).map_or("-", String::as_str),
    );
    let at = a
        .char_indices()
        .zip(b.chars())
        .find(|((_, x), y)| x != y)
        .map_or(a.len().min(b.len()), |((index, _), _)| index);
    let excerpt = |line: &str| {
        let start = line.floor_char_boundary(at.saturating_sub(160));
        let end = line.ceil_char_boundary((at + 240).min(line.len()));
        let head = line.split(" NodeStyle").next().unwrap_or(line);
        let head = &head[..head.ceil_char_boundary(head.len().min(200))];
        format!("{head} …{}…", &line[start..end])
    };
    panic!(
        "增量同步后的{what}和新挂的不一样（{} 对 {} 行，第 {first} 行第 {at} 字节起不同）\n增量：{}\n新挂：{}",
        ours.len(),
        theirs.len(),
        excerpt(a),
        excerpt(b)
    );
}

/// 文档里每个节点的组装路径、无障碍状态和整份样式，按文档顺序。节点编号不比。
///
/// 路径只留显式写的键：`#v0`、`#adopt-1` 这类段是视图层按建出时的位置自动起的名字，同一棵树先挂后插
/// 的行和一次建出的行会不一样，不代表结构不同。节点的先后和个数照样逐行比。
fn structure_lines(document: &RuntimeDocument) -> Vec<String> {
    let context = document.context();
    let world = context.world();
    let states = world
        .project_accessibility_in_viewport(document.document())
        .into_iter()
        .map(|node| {
            let state = format!(
                "disabled={} selected={:?} checked={:?} busy={} invalid={}",
                node.disabled, node.selected, node.checked, node.busy, node.invalid
            );
            (node.id, state)
        })
        .collect::<HashMap<_, _>>();
    world
        .document_order(document.document())
        .into_iter()
        .filter(|id| !is_closed_menu_scroll(world, *id))
        .map(|id| {
            let path = context
                .assembly_path(id)
                .map(|path| explicit_keys(&path))
                .unwrap_or_default();
            let kind = world.component_type(id).map_or("", |kind| kind.as_str());
            let style = world
                .node_style(id)
                .map(|style| format!("{style:?}"))
                .unwrap_or_default();
            format!(
                "{path} <{kind}> {} {style}",
                states.get(&id).map_or("", String::as_str)
            )
        })
        .collect()
}

/// 收着的弹层里 NanaUI 自己加的滚动容器。弹层第一次打开时框架才加它，收起后留着，所以开合过的文档比
/// 新挂的多这一层；框架自己比对增量和冷布局时也略过它。只认弹层或菜单的直接子节点、没有盒子的那一个，
/// 里面的内容照样逐个比，开着的弹层两边都有它、也照样比。
fn is_closed_menu_scroll(world: &UiWorld, id: StableNodeId) -> bool {
    world.component_type(id).map(|kind| kind.as_str())
        == Some(crate::component_type::<ScrollView>())
        && world
            .parent_id(id)
            .and_then(|menu| world.widget_visual_as::<MenuSurfaceVisual>(menu))
            .is_some_and(|menu| !menu.open)
        && world
            .layout_box(id)
            .is_none_or(|bounds| bounds.width == 0.0 && bounds.height == 0.0)
}

/// 去掉组装路径里自动起名的段（以 `#` 开头），只留显式写的键。
fn explicit_keys(path: &str) -> String {
    path.split('/')
        .filter(|segment| !segment.starts_with('#'))
        .collect::<Vec<_>>()
        .join("/")
}

/// 一个节点的可比较部分。盒子取到 0.1 像素，节点编号不比。
fn semantic_lines(nodes: &[AccessibilityNode]) -> Vec<String> {
    nodes
        .iter()
        .map(|node| {
            let bounds = node.bounds;
            format!(
                "{:?} {:?} {:?} {:.1},{:.1} {:.1}x{:.1}",
                node.role,
                node.label.as_deref().unwrap_or(""),
                node.value
                    .as_ref()
                    .map(|value| value.as_str())
                    .unwrap_or(""),
                bounds.x,
                bounds.y,
                bounds.width,
                bounds.height
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::ShellHarness;
    use crate::shell::{FinderMessage, ShellMessage, ShellPage, ShellViewModel};

    /// 支撑自身：输入框能接住预编辑，提交后发出搜索消息；消息归约同步之后，文档和同一 ViewModel
    /// 新挂的文档一致；反复同步不留下信号、副作用和作用域。
    #[test]
    fn harness_applies_messages_and_injects_a_preedit() {
        let mut harness = ShellHarness::mount(ShellViewModel::for_page(ShellPage::FileList));
        assert!(
            harness
                .document()
                .context()
                .world()
                .contains(harness.node("MomoBako"))
        );
        let search = harness.input("全局搜索");
        harness.focus(search);
        for (preedit, text) in [("fengmian", "封面"), ("zhong", "中")] {
            harness.compose(preedit);
            assert_eq!(harness.preedit(search).as_deref(), Some(preedit));
            harness.commit(text);
            assert_eq!(harness.preedit(search), None);
            let messages = harness.take_messages();
            assert!(
                messages.iter().any(|message| matches!(
                    message,
                    ShellMessage::Finder(FinderMessage::SetText(_))
                )),
                "提交组合输入后没有发出搜索消息"
            );
            for message in messages {
                harness.apply(message);
            }
            harness.flush();
        }
        assert_eq!(harness.value(search), "封面中");
        assert_eq!(harness.model.inspect.search_ui.finder.text, "封面中");
        let settled = ShellHarness::stats();
        for _ in 0..3 {
            harness.apply(ShellMessage::ThumbnailPixels(Vec::new()));
            harness.flush();
        }
        let after = ShellHarness::stats();
        assert_eq!(
            (after.signals, after.effects, after.scopes),
            (settled.signals, settled.effects, settled.scopes),
            "反复同步留下了响应式状态"
        );
        harness.assert_same_as_fresh_mount();
    }
}
