//! 一代插件里替宿主打开文件的各张表：图片、书、字体、模型、压缩包、设计稿、作品和导出格式，跟着插件一起换。

use std::path::Path;
use std::sync::Arc;

use super::archive_reader::ArchiveReaderTable;
use super::asset_reader::{AssetReaderTable, ReaderKind};
use super::design_reader::DesignReaderTable;
use super::exporter::ExporterTable;
use super::image_decoder::DecoderTable;
use super::page_reader::PageReaderTable;
use super::text_reader::TextReaderTable;
use super::work_reader::WorkReaderTable;
use crate::services::repository::NativePluginSpec;

#[derive(Default)]
pub(super) struct ReaderTables {
    images: Arc<DecoderTable>,
    pages: Arc<PageReaderTable>,
    texts: Arc<TextReaderTable>,
    fonts: Arc<AssetReaderTable>,
    models: Arc<AssetReaderTable>,
    archives: Arc<ArchiveReaderTable>,
    designs: Arc<DesignReaderTable>,
    works: Arc<WorkReaderTable>,
    exporters: Arc<ExporterTable>,
}

impl ReaderTables {
    /// 按清单排出每一种文件归哪个插件。
    pub(super) fn new(service_root: &Path, specs: &[NativePluginSpec]) -> Self {
        let assets = |kind| Arc::new(AssetReaderTable::new(kind, service_root, specs));
        Self {
            images: Arc::new(DecoderTable::new(service_root, specs)),
            pages: Arc::new(PageReaderTable::new(service_root, specs)),
            texts: Arc::new(TextReaderTable::new(service_root, specs)),
            fonts: assets(ReaderKind::Font),
            models: assets(ReaderKind::Model),
            archives: Arc::new(ArchiveReaderTable::new(service_root, specs)),
            designs: Arc::new(DesignReaderTable::new(service_root, specs)),
            works: Arc::new(WorkReaderTable::new(service_root, specs)),
            exporters: Arc::new(ExporterTable::new(specs)),
        }
    }

    /// 清掉上次运行留下的临时文件。只在启动、还没有调用时做。
    pub(super) fn clear_leftovers(&self) {
        self.images.clear_leftovers();
        self.pages.clear_leftovers();
        self.texts.clear_leftovers();
        self.fonts.clear_leftovers();
        self.models.clear_leftovers();
        self.archives.clear_leftovers();
        self.designs.clear_leftovers();
        self.works.clear_leftovers();
    }

    pub(super) fn images(&self) -> Arc<DecoderTable> {
        self.images.clone()
    }

    pub(super) fn pages(&self) -> Arc<PageReaderTable> {
        self.pages.clone()
    }

    pub(super) fn texts(&self) -> Arc<TextReaderTable> {
        self.texts.clone()
    }

    pub(super) fn assets(&self, kind: ReaderKind) -> Arc<AssetReaderTable> {
        match kind {
            ReaderKind::Font => self.fonts.clone(),
            ReaderKind::Model => self.models.clone(),
        }
    }

    pub(super) fn archives(&self) -> Arc<ArchiveReaderTable> {
        self.archives.clone()
    }

    pub(super) fn designs(&self) -> Arc<DesignReaderTable> {
        self.designs.clone()
    }

    pub(super) fn exporters(&self) -> Arc<ExporterTable> {
        self.exporters.clone()
    }

    pub(super) fn works(&self) -> Arc<WorkReaderTable> {
        self.works.clone()
    }
}
