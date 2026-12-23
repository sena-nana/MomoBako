//! 声音输出接口。
//!
//! 实现都在声音线程里打开和使用，不跨线程。Windows 用 WASAPI 共享模式（`wasapi.rs`）；其他平台没有实现，
//! 会话按没有声卡处理，时钟走系统时间。测试构建一律不打开声卡，单元测试用假输出。

use super::decoder::AudioFormat;

/// 一路打开了的声音输出。任何一个方法报错都表示这一路不能再用，声音线程会丢掉它重新打开。
pub(super) trait AudioOutput {
    /// 现在还能写进多少帧。
    fn writable(&mut self) -> Result<usize, String>;
    /// 写进整帧的样本，不超过 [`Self::writable`] 给的帧数。
    fn write(&mut self, samples: &[i16]) -> Result<(), String>;
    fn start(&mut self) -> Result<(), String>;
    /// 停在原处，写进去还没放的样本留着。
    fn pause(&mut self) -> Result<(), String>;
    /// 停下并丢掉没放的样本，[`Self::played`] 从零重新计。
    fn reset(&mut self) -> Result<(), String>;
    /// 上次重置以来真正放出去的帧数。
    fn played(&mut self) -> Result<u64, String>;
    /// 立刻改音量，已经写进去的样本也按新音量放。
    fn set_volume(&mut self, volume: f32) -> Result<(), String>;
}

/// 打开一路声音输出。设备拔掉、换了默认设备以后还会再调。
pub(super) type OpenOutput =
    Box<dyn FnMut(AudioFormat) -> Result<Box<dyn AudioOutput>, String> + Send>;

/// 本平台的声音输出。没有实现时为空。
pub(super) fn system() -> Option<OpenOutput> {
    #[cfg(all(windows, not(test)))]
    {
        Some(Box::new(super::wasapi::open))
    }
    #[cfg(not(all(windows, not(test))))]
    {
        None
    }
}
