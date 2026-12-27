//! 一帧一帧换的画面写进宿主纹理：看图、视频和动图共用。
//!
//! 尺寸没变时写进已经登记的那一张，只换像素；变了才新建一张。

use nana_ui::{
    ApplicationWindow, GpuTextureDescriptor, GpuTextureFormat, GpuTextureRegion, GpuTextureUsages,
    HostTexture, HostTextureAlphaMode, RuntimeProgramContext,
};

use crate::shell::ShellMessage;
use crate::thumbnail_host::premultiplied;
use crate::{MomoBakoApplication, NativePreviewGpu};

/// 指针底下的动图卡片取画面的槽。
pub(crate) const CARD_SLOT: &str = "card-motion";

/// 要显示的一帧。`token` 没变就是同一帧，不再写。
pub(crate) struct HostFrame<'a> {
    pub token: String,
    pub width: u32,
    pub height: u32,
    pub rgba: &'a [u8],
}

/// 把一帧写进 `slot`。`hosted` 记着槽里现在是什么；没有画面时把槽卸掉。
pub(crate) fn publish(
    slot: &'static str,
    hosted: &mut Option<NativePreviewGpu>,
    frame: Option<HostFrame<'_>>,
    window: &mut ApplicationWindow,
    context: &RuntimeProgramContext<ShellMessage>,
) {
    let Some(frame) = frame else {
        *hosted = None;
        window.textures.remove(slot);
        return;
    };
    let (width, height) = (frame.width, frame.height);
    let region = GpuTextureRegion::full(width, height);
    let stride = width.saturating_mul(4);
    let same_size = hosted
        .as_mut()
        .filter(|hosted| hosted.width == width && hosted.height == height);
    if let Some(hosted) = same_size {
        if hosted.token == frame.token {
            return;
        }
        let pixels = premultiplied(frame.rgba);
        if let Err(error) = context
            .gpu()
            .write_texture(&hosted.texture, region, &pixels, stride)
        {
            eprintln!("Nana 画面更新失败（{slot}）：{error}");
            return;
        }
        window.textures.invalidate(slot);
        hosted.token = frame.token;
        return;
    }
    let texture = match context.gpu().create_texture(&GpuTextureDescriptor {
        label: Some(slot),
        width,
        height,
        format: GpuTextureFormat::RGBA8_UNORM_SRGB,
        usage: GpuTextureUsages::SAMPLED | GpuTextureUsages::COPY_DST,
    }) {
        Ok(texture) => texture,
        Err(error) => {
            eprintln!("Nana 画面的纹理创建失败（{slot}，{width}x{height}）：{error}");
            return;
        }
    };
    let pixels = premultiplied(frame.rgba);
    if let Err(error) = context
        .gpu()
        .write_texture(&texture, region, &pixels, stride)
    {
        eprintln!("Nana 画面上传失败（{slot}）：{error}");
        return;
    }
    window.textures.register(
        slot,
        HostTexture::new(&texture),
        width,
        height,
        HostTextureAlphaMode::Premultiplied,
    );
    *hosted = Some(NativePreviewGpu {
        token: frame.token,
        width,
        height,
        texture,
    });
}

/// 指针底下那张卡片的动图。
pub(crate) fn publish_card(
    app: &mut MomoBakoApplication,
    window: &mut ApplicationWindow,
    context: &RuntimeProgramContext<ShellMessage>,
) {
    let picture = app.shell.motion.card_picture();
    if picture.is_none() && app.card_gpu.is_none() {
        return;
    }
    let frame = picture.map(|(frame, token)| HostFrame {
        token,
        width: frame.width,
        height: frame.height,
        rgba: &frame.rgba,
    });
    publish(CARD_SLOT, &mut app.card_gpu, frame, window, context);
}
