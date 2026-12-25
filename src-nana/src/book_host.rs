//! 把书页的画面登记成宿主纹理。
//!
//! 像素在归约以前从消息里拿走（[`BookHost::queue`]），状态里只留「这一页有了」；下一帧上传、登记到
//! `book-page:` 开头的槽上。状态不要了的页当帧卸掉，所以手上最多是眼前和前后几开，加几十张小图。

use std::collections::BTreeMap;

use nana_ui::{ApplicationWindow, HostTexture, RuntimeProgramContext};

use crate::MomoBakoApplication;
use crate::shell::ShellMessage;
use crate::shell::read_page::{PageSlot, ReadMessage, ReadState};
use crate::thumbnail_host::{PendingThumb, TextureTable, premultiply_srgb, upload_texture};

/// 等上传的和已经登记的书页。
pub(crate) struct BookHost<T> {
    pending: Vec<(PageSlot, PendingThumb)>,
    held: BTreeMap<PageSlot, T>,
}

impl<T> Default for BookHost<T> {
    fn default() -> Self {
        Self {
            pending: Vec::new(),
            held: BTreeMap::new(),
        }
    }
}

impl<T> BookHost<T> {
    /// 从取回来的页里拿走像素，预乘以后等下一帧上传。认不出是哪一批的（已经不看了）直接丢掉。
    pub(crate) fn queue(&mut self, state: &ReadState, message: &mut ReadMessage) {
        let ReadMessage::Taken { ask, pages } = message else {
            return;
        };
        for (index, page) in pages {
            let Ok(frame) = page else {
                continue;
            };
            let mut rgba = std::mem::take(&mut frame.rgba);
            let Some(slot) = state.asked(*ask, *index) else {
                continue;
            };
            if rgba.len() != frame.width as usize * frame.height as usize * 4 {
                *page = Err("画面的像素不完整".into());
                continue;
            }
            premultiply_srgb(&mut rgba);
            let thumb = PendingThumb {
                path: slot.name(),
                width: frame.width,
                height: frame.height,
                rgba,
            };
            self.pending.push((slot, thumb));
        }
    }

    /// 准备帧：上传新到的，卸掉不要了的。返回传不进显卡的那几页。
    pub(crate) fn publish(
        &mut self,
        state: &ReadState,
        table: &mut impl TextureTable<T>,
        mut upload: impl FnMut(&PendingThumb) -> Result<T, String>,
    ) -> Vec<PageSlot> {
        let mut failed = Vec::new();
        for (slot, page) in std::mem::take(&mut self.pending) {
            if !state.keeps(&slot) {
                continue;
            }
            match upload(&page) {
                Ok(texture) => {
                    table.register(&page.path, &texture, page.width, page.height);
                    self.held.insert(slot, texture);
                }
                Err(error) => {
                    eprintln!("Nana 书页纹理上传失败：{}：{error}", page.path);
                    failed.push(slot);
                }
            }
        }
        self.held.retain(|slot, _| {
            let kept = state.keeps(slot);
            if !kept {
                table.remove(&slot.name());
            }
            kept
        });
        failed
    }
}

impl MomoBakoApplication {
    /// 每帧准备时上传书页。传不进去的告诉归约，写成看不了的原因。
    pub(crate) fn publish_book(
        &mut self,
        window: &mut ApplicationWindow,
        context: &RuntimeProgramContext<ShellMessage>,
    ) {
        let read = &self.shell.read;
        let failed = self.book.publish(read, &mut window.textures, |page| {
            upload_texture(context, page)
        });
        if !failed.is_empty() {
            context.dispatch(ShellMessage::Read(ReadMessage::Unusable(failed)));
        }
    }
}

/// 产品里用的那一份。
pub(crate) type HostedBook = BookHost<HostTexture>;
