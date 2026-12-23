//! 解码线程和声音线程用的 COM 多线程套间。

use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};

/// 进了套间就在放掉时退出。必须比同一线程里的 COM 对象活得久，放在结构体的最后一个字段。
pub(super) struct ComApartment(bool);

impl ComApartment {
    pub(super) fn enter() -> Self {
        let entered = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if entered.is_err() {
            eprintln!("Nana 播放线程的 COM 初始化返回 {entered:?}，仍继续尝试");
        }
        Self(entered.is_ok())
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}
