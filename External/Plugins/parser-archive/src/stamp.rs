//! 几种格式的修改时间统一写成 RFC 3339。

/// Unix 秒，写成 UTC。
pub fn utc(seconds: i64) -> String {
    let (day, second) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
    // 按公历算年月日：从 0000-03-01 数起，400 年一轮。
    let shifted = day + 719_468;
    let era = shifted.div_euclid(146_097);
    let of_era = shifted.rem_euclid(146_097);
    let year = (of_era - of_era / 1_460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year + year / 4 - year / 100);
    let month = (5 * of_year + 2) / 153;
    let date = of_year - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    let year = year + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{date:02}T{:02}:{:02}:{:02}Z",
        second / 3600,
        second / 60 % 60,
        second % 60
    )
}

/// DOS 日期和时间，存的是打包那台电脑的当地时间，不写时区。
pub fn dos(date: u16, time: u16) -> Option<String> {
    let (month, day) = (date >> 5 & 15, date & 31);
    if !(1..=12).contains(&month) || day == 0 {
        return None;
    }
    Some(format!(
        "{:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}",
        1980 + (date >> 9),
        (time >> 11).min(23),
        (time >> 5 & 63).min(59),
        (time & 31).min(29) * 2
    ))
}
