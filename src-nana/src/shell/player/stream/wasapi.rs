#![allow(unsafe_op_in_unsafe_fn)]
//! Windows 的声音输出：WASAPI 共享模式，按文件自己的采样率和声道数开流，由系统混音器换算。
//!
//! 已播放的帧数取自 `IAudioClock`，是播放会话的主时钟。设备拔掉时任何一次调用都会报错；系统换了默认设备时原来的流
//! 不会报错，这里每秒核对一次默认设备。两种情况都由声音线程丢掉这一路重新打开。

use std::time::{Duration, Instant};

use windows::Win32::Media::Audio::{
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, IAudioClient, IAudioClock, IAudioRenderClient,
    IAudioStreamVolume, IMMDeviceEnumerator, MMDeviceEnumerator, WAVE_FORMAT_PCM, WAVEFORMATEX,
    eConsole, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree};

use super::apartment::ComApartment;
use super::decoder::AudioFormat;
use super::output::AudioOutput;

/// 声卡缓冲的时长，单位 100 纳秒。声音线程每 10 毫秒补一次，200 毫秒经得起一时的调度延迟。
const BUFFER_HNS: i64 = 2_000_000;
/// 每隔这么久看一次默认设备换了没有。
const DEVICE_CHECK: Duration = Duration::from_secs(1);

struct WasapiOutput {
    client: IAudioClient,
    render: IAudioRenderClient,
    clock: IAudioClock,
    volume: IAudioStreamVolume,
    devices: IMMDeviceEnumerator,
    device_id: String,
    checked: Instant,
    format: AudioFormat,
    capacity: u32,
    frequency: u64,
    _apartment: ComApartment,
}

/// 在默认输出设备上开一路流，停着等第一批样本。
pub(super) fn open(format: AudioFormat) -> Result<Box<dyn AudioOutput>, String> {
    let apartment = ComApartment::enter();
    let output = unsafe { open_default(format, apartment) }.map_err(text)?;
    Ok(Box::new(output))
}

fn text(error: windows::core::Error) -> String {
    error.to_string()
}

unsafe fn open_default(
    format: AudioFormat,
    apartment: ComApartment,
) -> windows::core::Result<WasapiOutput> {
    let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
    let device_id = default_device(&devices)?;
    let device = devices.GetDefaultAudioEndpoint(eRender, eConsole)?;
    let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
    let block = format.channels * 2;
    let wave = WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_PCM as u16,
        nChannels: format.channels,
        nSamplesPerSec: format.sample_rate,
        nAvgBytesPerSec: format.sample_rate * u32::from(block),
        nBlockAlign: block,
        wBitsPerSample: 16,
        cbSize: 0,
    };
    client.Initialize(
        AUDCLNT_SHAREMODE_SHARED,
        AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
        BUFFER_HNS,
        0,
        &wave,
        None,
    )?;
    let clock: IAudioClock = client.GetService()?;
    Ok(WasapiOutput {
        render: client.GetService()?,
        volume: client.GetService()?,
        frequency: clock.GetFrequency()?.max(1),
        clock,
        capacity: client.GetBufferSize()?,
        client,
        devices,
        device_id,
        checked: Instant::now(),
        format,
        _apartment: apartment,
    })
}

/// 默认输出设备的编号。
unsafe fn default_device(devices: &IMMDeviceEnumerator) -> windows::core::Result<String> {
    let id = devices
        .GetDefaultAudioEndpoint(eRender, eConsole)?
        .GetId()?;
    let shown = String::from_utf16_lossy(id.as_wide());
    CoTaskMemFree(Some(id.as_ptr().cast_const().cast()));
    Ok(shown)
}

impl WasapiOutput {
    fn check_device(&mut self) -> Result<(), String> {
        if self.checked.elapsed() < DEVICE_CHECK {
            return Ok(());
        }
        self.checked = Instant::now();
        let current = unsafe { default_device(&self.devices) }.map_err(text)?;
        if current != self.device_id {
            return Err("系统换了默认输出设备".into());
        }
        Ok(())
    }
}

impl AudioOutput for WasapiOutput {
    fn writable(&mut self) -> Result<usize, String> {
        self.check_device()?;
        let queued = unsafe { self.client.GetCurrentPadding() }.map_err(text)?;
        Ok(self.capacity.saturating_sub(queued) as usize)
    }

    fn write(&mut self, samples: &[i16]) -> Result<(), String> {
        let frames = u32::try_from(samples.len() / usize::from(self.format.channels))
            .map_err(|error| error.to_string())?;
        unsafe {
            let buffer = self.render.GetBuffer(frames).map_err(text)?;
            let length = frames as usize * usize::from(self.format.channels);
            std::ptr::copy_nonoverlapping(samples.as_ptr(), buffer.cast::<i16>(), length);
            self.render.ReleaseBuffer(frames, 0).map_err(text)
        }
    }

    fn start(&mut self) -> Result<(), String> {
        unsafe { self.client.Start() }.map_err(text)
    }

    fn pause(&mut self) -> Result<(), String> {
        unsafe { self.client.Stop() }.map_err(text)
    }

    fn reset(&mut self) -> Result<(), String> {
        unsafe {
            self.client.Stop().map_err(text)?;
            self.client.Reset().map_err(text)
        }
    }

    fn played(&mut self) -> Result<u64, String> {
        let mut position = 0u64;
        unsafe { self.clock.GetPosition(&mut position, None) }.map_err(text)?;
        let frames =
            u128::from(position) * u128::from(self.format.sample_rate) / u128::from(self.frequency);
        Ok(u64::try_from(frames).unwrap_or(u64::MAX))
    }

    fn set_volume(&mut self, volume: f32) -> Result<(), String> {
        unsafe {
            let channels = self.volume.GetChannelCount().map_err(text)?;
            self.volume
                .SetAllVolumes(&vec![volume.clamp(0.0, 1.0); channels as usize])
                .map_err(text)
        }
    }
}

impl Drop for WasapiOutput {
    fn drop(&mut self) {
        // 设备已经拔掉时停不下来也没有声音了。
        if let Err(error) = unsafe { self.client.Stop() } {
            eprintln!("Nana 关闭声音输出时停声失败：{error}");
        }
    }
}
