//! 离屏验收用的 Runtime 文档：和产品窗口走同一个 `mount_shell`，只给测试和验收场景用（`acceptance` feature）。

use nana_ui::runtime::{DocumentId, FrameworkError};

use crate::shell::{ShellPage, ShellViewModel, mount_shell};

/// 为离屏验收创建与生产宿主相同的 Runtime 文档。
pub fn acceptance_document() -> Result<nana_ui::runtime::RuntimeDocument, FrameworkError> {
    acceptance_document_for(ShellPage::Loading)
}

/// 为离屏验收创建指定页面状态的生产 Runtime 文档。
pub fn acceptance_document_for(
    page: ShellPage,
) -> Result<nana_ui::runtime::RuntimeDocument, FrameworkError> {
    acceptance_document_for_model(ShellViewModel::for_page(page))
}

/// 按离屏视口宽度挂载验收文档。不超过窄屏断点的视口走窄屏排布。
pub fn acceptance_document_at_width(
    mut model: ShellViewModel,
    width: f32,
) -> Result<nana_ui::runtime::RuntimeDocument, FrameworkError> {
    model.set_viewport_width(width);
    acceptance_document_for_model(model)
}

/// 为离屏验收挂载指定 ViewModel；仍然复用生产壳层挂载函数和同一棵 Runtime 树。
pub fn acceptance_document_for_model(
    model: ShellViewModel,
) -> Result<nana_ui::runtime::RuntimeDocument, FrameworkError> {
    let document_id = DocumentId::new(1).expect("document id 1 is valid");
    let mut document = nana_ui::runtime::RuntimeDocument::new(document_id);
    mount_shell(&mut document, &model)?;
    Ok(document)
}

/// 做生产画完一帧以后做的事：歌词滚到唱到的那一行，书滚到正在看的那一页。动了返回真，调用方再排一次版。
pub fn acceptance_presented(
    document: &mut nana_ui::runtime::RuntimeDocument,
    model: &ShellViewModel,
) -> bool {
    crate::shell::settle_registered(document, model)
}

/// 离屏截图时画 3D 模型，和产品每帧准备时用同一个宿主。截完图以前要留着。
#[derive(Default)]
pub struct AcceptanceModelHost(crate::model_host::ModelHost);

impl AcceptanceModelHost {
    /// 照现在的样子画一帧，画面大小按一倍缩放。
    pub fn draw(
        &mut self,
        model: &ShellViewModel,
        gpu: &nana_ui::GpuContext,
        textures: &nana_ui::HostTextureRegistry,
    ) {
        let shot = crate::shell::model_page::shot(model);
        let size = shot.as_ref().map_or([1, 1], |shot| {
            [shot.stage.0, shot.stage.1].map(|side| side.round().max(1.0) as u32)
        });
        let undrawn = self.0.draw(shot.as_ref(), gpu, textures, size);
        assert_eq!(undrawn, None, "模型没有画出来");
    }
}
