//! NanaUI 组件类型标识，按类型在文档里找节点时用。
//!
//! NanaUI 的 `component_descriptors` 只能按标签查，公开的类型常量不全；这里从组件类型自己的
//! `ComponentView::TYPE_ID` 取，类型名写错或组件没有标识都编译不过，不用在运行时处理查不到的情况。

use nana_ui::runtime::ComponentView;

/// 组件类型 `C` 的标识，交给 `UiWorld::nodes_of_component`。
pub(crate) const fn component_type<C: ComponentView>() -> &'static str {
    const {
        match C::TYPE_ID {
            Some(id) => id,
            None => panic!("组件没有类型标识"),
        }
    }
}
