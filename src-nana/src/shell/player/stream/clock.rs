//! 播放会话的时钟：给出「现在放到哪里」，单位是微秒。
//!
//! 有声卡时以声卡已经播放的采样数为准，两次读数之间按系统时间补上；没有音轨或没有声卡时只按系统时间走。
//! 时刻都由调用方传进来，测试不用等真实时间。

use std::time::{Duration, Instant};

/// 声卡两次报数之间最多按系统时间往前补这么多。声卡卡住时，画面不会丢下声音自己往前跑。
const DEVICE_LEAD: Duration = Duration::from_millis(60);

/// 主时钟。
#[derive(Debug)]
pub(super) struct MediaClock {
    /// 锚点处的播放位置。
    base_us: u64,
    /// 锚点的时刻。为空时停着。
    anchor: Option<Instant>,
    /// 位置由声卡报数校准。
    by_device: bool,
    /// 上次读出的位置。同一次跳转以后读数只进不退。
    floor_us: u64,
}

impl MediaClock {
    /// 停在 `position_us` 的时钟。
    pub(super) fn at(position_us: u64) -> Self {
        Self {
            base_us: position_us,
            anchor: None,
            by_device: false,
            floor_us: position_us,
        }
    }

    /// 跳到新位置并停下，等新位置的数据到了再走。只有这里允许读数变小。
    pub(super) fn seek(&mut self, position_us: u64) {
        *self = Self::at(position_us);
    }

    /// 从停着的位置开始走。已经在走时不动。
    pub(super) fn start(&mut self, now: Instant) {
        self.anchor.get_or_insert(now);
    }

    /// 停在当前位置。
    pub(super) fn stop(&mut self, now: Instant) {
        if self.anchor.is_some() {
            self.base_us = self.position(now);
            self.anchor = None;
        }
    }

    /// 声卡报数：已经播放到 `position_us`。
    pub(super) fn calibrate(&mut self, position_us: u64, now: Instant) {
        self.base_us = position_us;
        self.by_device = true;
        if self.anchor.is_some() {
            self.anchor = Some(now);
        }
    }

    /// 改由系统时间接着走：音轨放完了，或者声卡没了。
    pub(super) fn release(&mut self, now: Instant) {
        if !self.by_device {
            return;
        }
        self.base_us = self.position(now);
        self.by_device = false;
        if self.anchor.is_some() {
            self.anchor = Some(now);
        }
    }

    /// 现在的播放位置。
    pub(super) fn position(&mut self, now: Instant) -> u64 {
        let elapsed = self
            .anchor
            .map(|anchor| now.saturating_duration_since(anchor))
            .unwrap_or_default();
        let elapsed = if self.by_device {
            elapsed.min(DEVICE_LEAD)
        } else {
            elapsed
        };
        let elapsed = u64::try_from(elapsed.as_micros()).unwrap_or(u64::MAX);
        self.floor_us = self.floor_us.max(self.base_us.saturating_add(elapsed));
        self.floor_us
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(value: u64) -> Duration {
        Duration::from_millis(value)
    }

    /// 系统时钟：走的时候按真实时间，暂停期间不动，接着走不补暂停的时间。
    #[test]
    fn the_system_clock_ignores_the_time_spent_paused() {
        let start = Instant::now();
        let mut clock = MediaClock::at(0);
        assert_eq!(clock.position(start + ms(500)), 0, "没开始时不走");
        clock.start(start);
        assert_eq!(clock.position(start + ms(250)), 250_000);
        clock.stop(start + ms(300));
        assert_eq!(clock.position(start + ms(9_000)), 300_000);
        clock.start(start + ms(9_000));
        assert_eq!(clock.position(start + ms(9_100)), 400_000);
    }

    /// 声卡报数是准的：两次报数之间补时间有上限；报数略小于已经读出的位置时停一下，不倒退。
    #[test]
    fn device_reports_win_and_the_reading_never_goes_back() {
        let start = Instant::now();
        let mut clock = MediaClock::at(1_000_000);
        clock.start(start);
        clock.calibrate(1_000_000, start);
        assert_eq!(clock.position(start + ms(20)), 1_020_000);
        assert_eq!(
            clock.position(start + ms(5_000)),
            1_060_000,
            "声卡卡住时最多补 60 毫秒"
        );
        clock.calibrate(1_050_000, start + ms(5_000));
        assert_eq!(clock.position(start + ms(5_000)), 1_060_000, "不倒退");
        assert_eq!(clock.position(start + ms(5_020)), 1_070_000);
    }

    /// 声卡没了以后从当前位置改按系统时间走，不再有补时间的上限。
    #[test]
    fn a_released_clock_continues_on_system_time() {
        let start = Instant::now();
        let mut clock = MediaClock::at(0);
        clock.start(start);
        clock.calibrate(400_000, start);
        clock.release(start + ms(10));
        assert_eq!(clock.position(start + ms(1_010)), 1_410_000);
    }

    /// 跳转可以往回，跳完停住等数据。
    #[test]
    fn seeking_moves_back_and_holds() {
        let start = Instant::now();
        let mut clock = MediaClock::at(0);
        clock.start(start);
        assert_eq!(clock.position(start + ms(900)), 900_000);
        clock.seek(100_000);
        assert_eq!(clock.position(start + ms(2_000)), 100_000);
    }
}
