//! 文件表面的缩略图状态：挂着的缩略图等空闲再解码，解码出的原始宽高写回列表行，宿主卸掉的纹理
//! 写回成没有纹理，请后端刷新单条缩略图，以及自定义缩略图保存、清除和刷新以后的写回。
//! 分类视图（未分类、未标签、最近使用）画的是 `category_rows`，和目录、智能文件夹是三份行，纹理和宽高都要写到。
//!
//! 解码在调度里做（`dispatch/files.rs`、`thumbs.rs`），纹理由宿主按 `thumb:{path}` 登记和回收
//! （`thumbnail_host.rs`、`thumbnail_cache.rs`）；这里只排 `DecodeThumbnails` 请求，记下哪些行的纹理
//! 已经能画。宿主报告了挂着的缩略图以后，只解码挂着的：滚出视口的行纹理可能被回收，再滚回来时按挂着的
//! 重新解码，不在视口外整目录解码。

use std::collections::{HashMap, HashSet};

use super::super::thumbs::ThumbnailFrame;
use super::{FileContext, FileRow, FilesEffect, FilesState};

/// 虚拟列表滚动停下以后等这么久再预取：解码挂着的缩略图，或读来源目录的下一页（`virtual_prefetch.rs`）。
pub(super) const PREFETCH_IDLE_MS: u64 = 420;

/// 两份宽高是同一个形状。缩略图取整会差一点，不算变，免得已经按原图排好的行再动一次。
fn same_shape(known: (u32, u32), decoded: (u32, u32)) -> bool {
    let ratio = |(width, height): (u32, u32)| f64::from(width) / f64::from(height.max(1));
    known.0 > 0 && known.1 > 0 && (ratio(known) / ratio(decoded) - 1.0).abs() < 0.02
}

impl FilesState {
    /// 虚拟列表还有下一页时，空闲 `PREFETCH_IDLE_MS` 后再解码缩略图。
    pub fn schedule_thumbnail_prefetch(&mut self, has_more: bool, now_ms: u64) {
        self.prefetch_due_ms = has_more.then_some(now_ms.saturating_add(PREFETCH_IDLE_MS));
    }

    pub fn poll_thumbnail_prefetch(&mut self, now_ms: u64, paths: &[String]) -> bool {
        if self.prefetch_due_ms.is_some_and(|due| now_ms >= due) {
            self.prefetch_due_ms = None;
            if !paths.is_empty() {
                self.request_decode(paths.to_vec());
            }
            return true;
        }
        false
    }

    /// 读目录（含续读）的快照到了：还有缩略图或下一页时，等空闲间隔再解码，不在快照到达的同一拍发出请求；
    /// 新来的行里可能有还没生成缩略图的，生成队列下一次收尾重新挑（`shell/files/ensure.rs`）。
    pub(super) fn arm_thumbnail_prefetch(&mut self) {
        let needs = self.has_more || !self.undecoded_thumbnail_paths().is_empty();
        self.schedule_thumbnail_prefetch(needs, self.prefetch_clock);
        self.ensure.mark_rows_changed();
    }

    /// 还要解码的缩略图文件：目录、智能文件夹和分类视图里没有纹理、没请求过的，宿主报告过挂着的缩略图时
    /// 只取挂着的。同一个文件只出现一次。
    pub fn undecoded_thumbnail_paths(&self) -> Vec<String> {
        let mut seen = HashSet::new();
        self.each_listed_row()
            .filter(|row| !row.texture_ready)
            .filter_map(thumbnail_file)
            .chain(
                self.search_covers
                    .iter()
                    .filter(|(_, ready)| !**ready)
                    .map(|(path, _)| path.as_str()),
            )
            .filter(|path| !self.decode_requested.contains(*path))
            .filter(|path| {
                self.mounted_thumbnails
                    .as_ref()
                    .is_none_or(|mounted| mounted.contains(*path))
            })
            .filter(|path| seen.insert(*path))
            .map(str::to_string)
            .collect()
    }

    /// 宿主报告文档里挂着的缩略图文件。和上次不同时记下；挂着的里面有还没解码的，就重新等一个空闲间隔
    /// 再解码（滚动中一直推迟，停下 `PREFETCH_IDLE_MS` 以后才解码）。
    pub(crate) fn note_mounted_thumbnails(&mut self, mounted: HashSet<String>) {
        if self.mounted_thumbnails.as_ref() == Some(&mounted) {
            return;
        }
        self.mounted_thumbnails = Some(mounted);
        self.mounted_version = self.mounted_version.wrapping_add(1);
        if !self.undecoded_thumbnail_paths().is_empty() {
            self.schedule_thumbnail_prefetch(true, self.prefetch_clock);
        }
    }

    /// 挂着的缩略图文件。宿主还没报告过时为 `None`。
    pub(crate) fn mounted_thumbnails(&self) -> Option<&HashSet<String>> {
        self.mounted_thumbnails.as_ref()
    }

    /// 挂着的缩略图变过几次。
    pub(crate) fn mounted_version(&self) -> u64 {
        self.mounted_version
    }

    /// 目录、智能文件夹、分类视图和搜索结果引用的缩略图文件。不在这里面、也不挂着的纹理可以立刻卸掉。
    pub(crate) fn listed_thumbnails(&self) -> HashSet<String> {
        self.each_listed_row()
            .filter_map(thumbnail_file)
            .chain(self.search_covers.keys().map(String::as_str))
            .map(str::to_string)
            .collect()
    }

    /// 宿主卸掉了这些缩略图的纹理：对应的行回到类型图标，再挂出来时重新解码。返回有没有行变了。
    pub(crate) fn note_thumbnails_released(&mut self, paths: &[String]) -> bool {
        let released: HashSet<&str> = paths.iter().map(String::as_str).collect();
        let mut changed = self.edit_listed_rows(
            |row| {
                row.texture_ready && thumbnail_file(row).is_some_and(|path| released.contains(path))
            },
            |row| row.texture_ready = false,
        ) > 0;
        for path in paths {
            if let Some(ready) = self.search_covers.get_mut(path) {
                changed |= std::mem::take(ready);
            }
        }
        changed
    }

    /// 宿主没能把这些缩略图上传成纹理：行回到类型图标，记成已经试过，不在每次空闲时重试。
    pub(crate) fn note_thumbnails_failed(&mut self, paths: &[String]) -> bool {
        self.decode_requested.extend(paths.iter().cloned());
        self.note_thumbnails_released(paths)
    }

    pub fn prefetch_pending(&self) -> bool {
        self.prefetch_due_ms.is_some()
            || self.content_due_ms().is_some()
            || self.virtual_page_pending()
            || self.organize.waiting()
    }

    /// 空闲时钟走 `step_ms`（宿主交过来的计时器时间），返回现在的时刻。
    ///
    /// 挂着的缩略图解码，和来源目录下一页的缩略图预取，共用这一只钟。
    pub fn tick_prefetch(&mut self, step_ms: u64) -> u64 {
        self.prefetch_clock = self.prefetch_clock.saturating_add(step_ms);
        self.prefetch_clock
    }

    /// 最早的一次预取离现在还有多少毫秒，没有在等的预取时为 `None`。
    pub(crate) fn prefetch_due_in(&self) -> Option<u64> {
        [
            self.prefetch_due_ms,
            self.content_due_ms(),
            self.virtual_page_due_ms(),
        ]
        .into_iter()
        .flatten()
        .map(|due| due.saturating_sub(self.prefetch_clock))
        .chain(self.organize.due_in(self.prefetch_clock))
        .min()
    }

    /// 用解码出的原始宽高替换布局，并按像素取样色板。同一张缩略图在目录、智能文件夹和分类视图里各有一行时一起更新，
    /// 分类视图的卡片才能从类型图标换成缩略图。色板按缩略图文件记下，元数据没有色板时详情和预览才用它。
    pub(in crate::shell) fn note_thumbnail_sizes(&mut self, frames: &[ThumbnailFrame]) {
        for frame in frames {
            self.decode_requested.remove(&frame.path);
            if frame.natural_width == 0 || frame.natural_height == 0 {
                eprintln!(
                    "Nana 缩略图没有可用尺寸，分类视图和目录都不换成纹理：{}",
                    frame.path
                );
                continue;
            }
            self.edit_listed_rows(
                |row| row.thumbnail_path.as_deref() == Some(frame.path.as_str()),
                |row| {
                    if !same_shape(
                        (row.pixel_width, row.pixel_height),
                        (frame.natural_width, frame.natural_height),
                    ) {
                        row.pixel_width = frame.natural_width;
                        row.pixel_height = frame.natural_height;
                    }
                    row.texture_ready = true;
                },
            );
            if let Some(ready) = self.search_covers.get_mut(&frame.path) {
                *ready = true;
            }
            self.note_sampled_palette(frame);
        }
    }

    /// 把这一张缩略图的取样色板记在文件路径上。没有路径、像素对不上或取不出颜色时不覆盖上次的结果。
    fn note_sampled_palette(&mut self, frame: &ThumbnailFrame) {
        let path = frame.path.trim();
        if path.is_empty() {
            eprintln!("Nana 缩略图色板没有文件路径，不取样");
            return;
        }
        let colors = super::super::palette::sample_rgba(frame.width, frame.height, &frame.rgba);
        if !colors.is_empty() {
            self.sampled_palettes.insert(path.to_string(), colors);
        }
    }

    /// 元数据没有色板时，详情预览和预览页用的取样颜色。路径对不上时为空。
    pub(in crate::shell) fn sampled_palette(&self, thumbnail_path: Option<&str>) -> Vec<String> {
        let Some(path) = thumbnail_path
            .map(str::trim)
            .filter(|path| !path.is_empty())
        else {
            return Vec::new();
        };
        self.sampled_palettes.get(path).cloned().unwrap_or_default()
    }

    /// 自定义缩略图不锁整页变更。失败由调度器记错误。
    pub(crate) fn queue_thumbnail(&mut self, effect: FilesEffect) {
        self.effects.push(effect);
    }

    /// 把「保存封面」排进同一条缩略图通道。不把整页标成变更中。
    pub(in crate::shell) fn queue_cover_save(
        &mut self,
        repo_id: String,
        path: String,
        source_url: String,
        pasted: bool,
    ) {
        self.effects.push(FilesEffect::SaveCover {
            repo_id,
            path,
            source_url,
            pasted,
        });
    }

    /// 把保存、清除或刷新的结果写回这一行，并重新解码缩略图文件：刷新以后缓存路径不变、内容换了，纹理也要换。
    /// 没有路径时不假装已经有图。
    pub(in crate::shell) fn note_thumbnail_saved(
        &mut self,
        path: &str,
        thumbnail_path: Option<String>,
        custom: bool,
    ) {
        let edited = self.edit_listed_rows(
            |row| row.path == path,
            |row| apply_thumbnail(row, thumbnail_path.clone(), custom),
        );
        if edited == 0 {
            eprintln!("Nana 缩略图写回时找不到条目：{path}");
            return;
        }
        if let Some(thumb) = thumbnail_path.filter(|item| !item.trim().is_empty()) {
            self.request_decode(vec![thumb.trim().to_string()]);
        }
    }

    /// 「刷新缩略图」：请后端按源文件重新生成（`ensure_thumbnail` 的 `refresh`），
    /// 结果和自定义缩略图一样经 `ThumbnailSaved` 写回。
    pub(in crate::shell) fn refresh_thumbnail(&mut self, ctx: &FileContext, path: &str) {
        let Some(repo_id) = ctx.repo_id.clone() else {
            eprintln!("Nana 刷新缩略图没有活动仓库：{path}");
            self.note_error("刷新缩略图缺少仓库。".into());
            return;
        };
        let Some(kind) = self
            .each_listed_row()
            .find(|row| row.path == path)
            .map(|row| row.kind.clone())
        else {
            eprintln!("Nana 刷新缩略图的条目已经不在列表里：{path}");
            return;
        };
        self.effects.push(FilesEffect::MutateThumbnail {
            repo_id,
            path: path.to_string(),
            kind,
            action: "refresh".into(),
            source_path: None,
            image_bytes: None,
        });
    }

    /// 换上新列表时，同一个缩略图文件已经有纹理的行接着用它：重读目录、或分类视图按摘要重筛，都不让卡片闪回类型图标，
    /// 也不重新解码（缩略图文件没变）。新条目的元数据没给宽高时沿用解码出的原始宽高。
    /// 已经能画的图从目录、智能文件夹和分类视图三份里认。
    /// 内容换了的文件不沿用，按新的重新解码。
    pub(in crate::shell) fn carry_thumbnails(&mut self, incoming: &mut [FileRow]) {
        self.note_replaced(incoming);
        if !self.replaced.is_empty() {
            for row in incoming
                .iter()
                .filter(|row| self.replaced.contains(&row.path))
            {
                if let Some(path) = thumbnail_file(row) {
                    self.decode_requested.remove(path);
                }
            }
            self.schedule_thumbnail_prefetch(true, self.prefetch_clock);
        }
        let ready: HashMap<&str, (u32, u32)> = self
            .each_listed_row()
            .filter(|row| row.texture_ready && !self.replaced.contains(&row.path))
            .filter_map(|row| {
                thumbnail_file(row).map(|path| (path, (row.pixel_width, row.pixel_height)))
            })
            .collect();
        for row in incoming.iter_mut() {
            let Some(&(width, height)) = thumbnail_file(row).and_then(|path| ready.get(path))
            else {
                continue;
            };
            row.texture_ready = true;
            if row.pixel_width == 0 || row.pixel_height == 0 {
                row.pixel_width = width;
                row.pixel_height = height;
            }
        }
    }

    /// 列表换了以后，解码请求只留还在列表里的：换回来的目录里解码失败过的缩略图可以再试。换上的行里可能有
    /// 还没生成缩略图的，生成队列下一次收尾重新挑。
    pub(super) fn prune_decode_requests(&mut self) {
        let listed = self.listed_thumbnails();
        self.decode_requested.retain(|path| listed.contains(path));
        self.ensure.mark_rows_changed();
    }

    pub(super) fn request_decode(&mut self, paths: Vec<String>) {
        self.decode_requested.extend(paths.iter().cloned());
        self.effects.push(FilesEffect::DecodeThumbnails { paths });
    }

    /// 现在画得着的行：当前目录、智能文件夹查询结果、分类视图。分类视图不在前两份里。
    pub(super) fn each_listed_row(&self) -> impl Iterator<Item = &FileRow> {
        self.rows
            .iter()
            .chain(self.virtual_rows.iter())
            .chain(self.category_rows.iter())
    }

    /// 改三份列表里符合的行，返回改了几行。纹理和封面写回要三份一起改，卡片才跟着换。
    pub(super) fn edit_listed_rows(
        &mut self,
        matches: impl Fn(&FileRow) -> bool,
        mut edit: impl FnMut(&mut FileRow),
    ) -> usize {
        [
            &mut self.rows,
            &mut self.virtual_rows,
            &mut self.category_rows,
        ]
        .into_iter()
        .map(|rows| rows.edit_where(&matches, &mut edit))
        .sum()
    }
}

/// 行引用的缩略图文件（去掉首尾空白），没有时为 `None`。
fn thumbnail_file(row: &FileRow) -> Option<&str> {
    row.thumbnail_path
        .as_deref()
        .map(str::trim)
        .filter(|path| !path.is_empty())
}

fn apply_thumbnail(row: &mut FileRow, thumbnail_path: Option<String>, custom: bool) {
    row.thumbnail_path = thumbnail_path;
    row.thumbnail_custom = custom;
    row.texture_ready = false;
}
