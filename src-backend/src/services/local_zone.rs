//! 本机时区：某个时刻差 UTC 几秒、当地的某一天从什么时候开始。界面显示时间和按日期筛选用同一份。
//!
//! 偏移从 C 运行库的 `localtime` 取，含夏令时。读不到时按 UTC 并记一次日志。

/// 某个 UTC 时刻（Unix 秒）的本机时区偏移，单位秒，东边是正的。
pub fn offset_seconds(utc: i64) -> i64 {
    #[cfg(test)]
    if let Some(offset) = TEST_OFFSET.with(std::cell::Cell::get) {
        return offset;
    }
    system_offset(utc).unwrap_or_else(|| {
        static WARNED: std::sync::Once = std::sync::Once::new();
        WARNED.call_once(|| {
            crate::app_log!(
                "warn",
                "time",
                "readLocalZoneFailed",
                "读不到本机时区，时间按 UTC 算。",
                serde_json::json!({ "at": utc })
            );
        });
        0
    })
}

/// 当地这一天（1970-01-01 起的天数）开始的时刻，Unix 秒。
///
/// 算法：先拿 UTC 那一天的零点猜，用猜到的时刻自己的偏移再算一次，换夏令时的那天也对。
pub fn day_start(day: i64) -> i64 {
    let midnight = day * 86_400;
    let guess = midnight - offset_seconds(midnight);
    midnight - offset_seconds(guess)
}

#[cfg(test)]
thread_local! {
    static TEST_OFFSET: std::cell::Cell<Option<i64>> = const { std::cell::Cell::new(None) };
}

/// 测试里假装在另一个时区，只管当前线程。
#[cfg(test)]
pub(crate) fn pretend_offset(hours: Option<i64>) {
    TEST_OFFSET.with(|offset| offset.set(hours.map(|hours| hours * 3_600)));
}

/// C 运行库 `struct tm`。只读前六个字段。
#[repr(C)]
#[derive(Default)]
struct Tm {
    tm_sec: i32,
    tm_min: i32,
    tm_hour: i32,
    tm_mday: i32,
    tm_mon: i32,
    tm_year: i32,
    tm_wday: i32,
    tm_yday: i32,
    tm_isdst: i32,
    /// glibc 和 BSD 在 `tm_isdst` 后还有 `tm_gmtoff`、`tm_zone`，这里留足空间。
    #[cfg(not(windows))]
    tm_gmtoff: i64,
    #[cfg(not(windows))]
    tm_zone: usize,
}

#[cfg(windows)]
extern "C" {
    fn _localtime64_s(tm: *mut Tm, time: *const i64) -> i32;
}

#[cfg(not(windows))]
extern "C" {
    fn localtime_r(time: *const i64, tm: *mut Tm) -> *mut Tm;
}

fn system_offset(utc: i64) -> Option<i64> {
    let mut tm = Tm::default();
    #[cfg(windows)]
    // SAFETY: `tm` 和 `utc` 都是本函数里的有效内存，函数只写 `tm`。
    let ok = unsafe { _localtime64_s(&mut tm, &utc) } == 0;
    #[cfg(not(windows))]
    // SAFETY: 同上；`localtime_r` 是线程安全版本，只写 `tm`。
    let ok = unsafe { !localtime_r(&utc, &mut tm).is_null() };
    if !ok {
        return None;
    }
    let year = i64::from(tm.tm_year) + 1899;
    let leaps = year.div_euclid(4) - year.div_euclid(100) + year.div_euclid(400);
    // 公元元年起到这一年以前的天数，减去到 1970 年的，再加今年过了几天。
    let days = year * 365 + leaps - 719_162 + i64::from(tm.tm_yday);
    let clock = i64::from(tm.tm_hour) * 3_600 + i64::from(tm.tm_min) * 60 + i64::from(tm.tm_sec);
    Some(days * 86_400 + clock - utc)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_local_day_starts_earlier_in_the_east() {
        let midnight = 20_000 * 86_400;
        pretend_offset(Some(8));
        assert_eq!(day_start(20_000), midnight - 8 * 3_600);
        pretend_offset(Some(-5));
        assert_eq!(day_start(20_000), midnight + 5 * 3_600);
        pretend_offset(None);
        // 换算要和系统一致：偏移总在 14 小时以内，而且是整分钟。
        for utc in [0, 951_782_400, 1_791_445_860, 1_798_761_599] {
            let offset = system_offset(utc).expect("system zone");
            assert!(offset.abs() <= 14 * 3_600 && offset % 60 == 0, "{offset}");
        }
    }
}
