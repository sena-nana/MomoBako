//! 把书页的画面登记成宿主纹理。
//!
//! 像素在归约以前从消息里拿走（[`BookHost::queue`]），状态里只留「这一页有了」；下一帧上传、登记到
//! `book-page:` 开头的槽上。状态不要了的页当帧卸掉，所以手上最多是眼前和前后几开，加几十张小图。

use std::collections::BTreeMap;

use nana_ui::{ApplicationWindow, HostTexture, RuntimeProgramContext};

use crate::MomoBakoApplication;
use crate::shell::ShellMessage;
use crate::shell::read_page::{PageSlot, ReadMessage, ReadState, pieces};
use crate::thumbnail_host::{PendingThumb, TextureTable, premultiply_srgb, upload_texture};

/// 等上传的和已经登记的书页。
pub(crate) struct BookHost<T> {
    /// 一页一般是一张，很长的条漫页切成几张。
    pending: Vec<(PageSlot, Vec<PendingThumb>)>,
    held: BTreeMap<PageSlot, Vec<(u32, T)>>,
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
            self.pending
                .push((slot, cut(slot, frame.width, frame.height, rgba)));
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
            // 几张都传成了才换上。
            match page.iter().map(&mut upload).collect::<Result<Vec<_>, _>>() {
                Ok(textures) => {
                    for (piece, texture) in page.iter().zip(&textures) {
                        table.register(&piece.path, texture, piece.width, piece.height);
                    }
                    let count = textures.len();
                    let heights = page.iter().map(|piece| piece.height);
                    let before = self.held.insert(slot, heights.zip(textures).collect());
                    for piece in count..before.map_or(0, |before| before.len()) {
                        table.remove(&slot.piece(piece));
                    }
                }
                Err(error) => {
                    eprintln!("Nana 书页纹理上传失败：{}：{error}", slot.name());
                    // 旧画面还在槽里，接着用它；切成几张而且切法不一样的，拼起来会错位。
                    let fits = self.held.get(&slot).is_some_and(|held| {
                        let same = held.iter().zip(&page).all(|(one, two)| one.0 == two.height);
                        held.len() == page.len() && (held.len() == 1 || same)
                    });
                    if !fits {
                        failed.push(slot);
                    }
                }
            }
        }
        self.held.retain(|slot, textures| {
            let kept = state.keeps(slot);
            if !kept {
                for piece in 0..textures.len() {
                    table.remove(&slot.piece(piece));
                }
            }
            kept
        });
        failed
    }
}

/// 照 [`pieces`] 切成几张。只有一张时不复制像素。
fn cut(slot: PageSlot, width: u32, height: u32, rgba: Vec<u8>) -> Vec<PendingThumb> {
    let thumb = |piece: usize, height: u32, rgba: Vec<u8>| PendingThumb {
        path: slot.piece(piece),
        width,
        height,
        rgba,
    };
    if pieces(height).count() == 1 {
        return vec![thumb(0, height, rgba)];
    }
    let row = width as usize * 4;
    pieces(height)
        .enumerate()
        .map(|(piece, (top, tall))| {
            let part = &rgba[top as usize * row..(top + tall) as usize * row];
            thumb(piece, tall, part.to_vec())
        })
        .collect()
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::acceptance_gap_models;
    use crate::shell::read_page::{PageFrame, ReadEffect, read_message};

    /// 记下登记着哪些槽。
    #[derive(Default)]
    struct Table(BTreeMap<String, u32>);

    impl TextureTable<()> for Table {
        fn register(&mut self, slot: &str, _: &(), _: u32, height: u32) {
            self.0.insert(slot.to_string(), height);
        }

        fn remove(&mut self, slot: &str) {
            self.0.remove(slot);
        }
    }

    /// 很长的页切成几张登记；传不进去时说出来；书关了几张都卸掉。
    #[test]
    fn a_very_tall_page_is_uploaded_in_pieces() {
        let mut model = acceptance_gap_models()
            .into_iter()
            .find(|(scene, _)| *scene == "live-manga")
            .expect("看书的场景")
            .1;
        model.read.take_effects();
        model.reduce(read_message(ReadMessage::Go(100)));
        let asked = model.read.take_effects();
        let ask = asked.iter().find_map(|effect| match effect {
            ReadEffect::Take { ask, .. } => Some(ask.clone()),
            _ => None,
        });
        let ask = ask.expect("翻过去要取页");
        let frame = |height: u32| PageFrame {
            width: 2,
            height,
            natural: (2, height),
            rgba: vec![0xff; 2 * height as usize * 4],
        };
        let pages = ask
            .pages
            .iter()
            .map(|(index, _)| (*index, Ok(frame(10_000))));
        let mut message = ReadMessage::Taken {
            ask: ask.id,
            pages: pages.collect(),
        };
        let mut host = BookHost::default();
        host.queue(&model.read, &mut message);
        model.reduce(read_message(message));
        let mut table = Table::default();
        let failed = host.publish(&model.read, &mut table, |_| Ok(()));
        assert!(failed.is_empty());
        assert_eq!(table.0.len(), 2 * ask.pages.len());
        let heights = table.0.values().copied().take(2).collect::<Vec<_>>();
        assert_eq!(heights, [8192, 10_000 - 8191]);
        host.publish(&ReadState::default(), &mut table, |_| Ok(()));
        assert!(table.0.is_empty());
    }
}
