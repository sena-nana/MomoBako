//! 从网上取一张封面，只要内容，不进资源库。能连哪里、大小和时间的上限和收集用同一份下载（[`net`]）。

use super::*;

/// 一张最多多大，从开始到取完最多多久。
#[derive(Clone, Copy, Debug)]
pub(in super::super) struct CoverLimits {
    pub(in super::super) bytes: u64,
    pub(in super::super) total: Duration,
}

/// 取下来交回内容。先落在存字节的暂存文件夹里，读完就删；程序中途退出留下的由 [`clear_old_bytes`] 清掉。
pub(in super::super) fn download_bytes(
    service_root: &Path,
    url: &str,
    from: &AskedFrom,
    limits: CoverLimits,
    cancellation: &dyn CancellationCheck,
) -> Result<Vec<u8>, String> {
    let defaults = net::DownloadLimits::default();
    let limits = net::DownloadLimits {
        item_bytes: limits.bytes,
        batch_bytes: limits.bytes,
        stall: defaults.stall.min(limits.total),
        total: limits.total,
        ..defaults
    };
    let request = net::Request {
        url,
        headers: &BTreeMap::new(),
        from,
        refuse_pages: true,
    };
    let target = staging::spare_bytes_path(service_root)?;
    net::Download::new(limits, cancellation)
        .fetch(&request, &target, &|_, _| {})
        .map_err(|failure| failure.reason)?;
    let bytes = fs::read(&target).map_err(io_error);
    staging::remove_bytes(&target);
    bytes
}
