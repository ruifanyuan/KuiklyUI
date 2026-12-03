/*
 * Tencent is pleased to support the open source community by making KuiklyUI
 * available.
 * Copyright (C) 2026 Tencent. All rights reserved.
 * Licensed under the License of KuiklyUI;
 * you may not use this file except in compliance with the License.
 * You may obtain a copy of the License at
 * https://github.com/Tencent-TDS/KuiklyUI/blob/main/LICENSE
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the License for the specific language governing permissions and
 * limitations under the License.
 */

//! Port of `kuikly::util::Date` (`KRDate.h` / `KRDate.cpp`).
//!
//! # Timezone
//!
//! The C++ class splits timestamps with `localtime_r` and joins them with `mktime`,
//! so it is tied to the device timezone. This port has no timezone database: the
//! default constructors and [`Date::time`] work in UTC. Callers that need the C++
//! behaviour pass the device's UTC offset (seconds) to
//! [`Date::from_timestamp_ms_with_offset`] and [`Date::time_with_offset`]. DST
//! transitions are not modelled.
//!
//! # Normalisation
//!
//! Like `mktime`, [`Date::time`] rewrites out-of-range fields (month 13, day 32,
//! negative values, seconds carried from `SetMilliseconds`) into the canonical
//! `tm` form and recomputes day-of-year and day-of-week.

use std::fmt;
use std::time::{SystemTime, UNIX_EPOCH};

const SECS_PER_DAY: i64 = 86_400;

/// Calendar fields mirroring the `struct tm` members the C++ class stores.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Tm {
    /// Years since 1900 (`tm_year`).
    year: i32,
    /// Months since January, 0-11 after normalisation (`tm_mon`).
    mon: i32,
    /// Day of month, 1-31 after normalisation (`tm_mday`).
    mday: i32,
    hour: i32,
    min: i32,
    sec: i32,
    /// Days since January 1, 0-365 (`tm_yday`).
    yday: i32,
    /// Days since Sunday, 0-6 (`tm_wday`).
    wday: i32,
}

/// Date and time with millisecond precision, split into calendar fields.
///
/// Field accessors are intentionally not `const`: like the C++ class, reading the
/// timestamp normalises the stored fields.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Date {
    tm: Tm,
    millis: i32,
}

/// Errors reported by [`Date::parse`]. The C++ version throws from `std::stoi`
/// and `std::string::substr` instead.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParseError {
    /// The date string is shorter than the field position.
    UnexpectedEnd,
    /// The field does not start with a decimal integer.
    InvalidNumber,
    /// The field value does not fit in a C `int`.
    NumberOverflow,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ParseError::UnexpectedEnd => write!(f, "date string ended before field"),
            ParseError::InvalidNumber => write!(f, "field is not a decimal integer"),
            ParseError::NumberOverflow => write!(f, "field value overflows int"),
        }
    }
}

impl std::error::Error for ParseError {}

/// Returns true if `year` is a Gregorian leap year.
pub fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

/// Days in a month. `month` is 0-based (0 = January), matching `tm_mon`.
pub fn days_in_month(year: i32, month: i32) -> i32 {
    match month {
        0 | 2 | 4 | 6 | 7 | 9 | 11 => 31,
        3 | 5 | 8 | 10 => 30,
        1 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

/// Days from 1970-01-01 to `year-month-day` (Howard Hinnant's algorithm).
/// `day` may be any value, including 0 or negative; the month must be 1-12.
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let yoe = year - era * 400;
    let mp = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Inverse of [`days_from_civil`]: returns `(year, month 1-12, day)`.
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (if month <= 2 { year + 1 } else { year }, month, day)
}

fn clamp_i32(value: i64) -> i32 {
    i32::try_from(value).unwrap_or(if value < 0 { i32::MIN } else { i32::MAX })
}

fn tm_from_unix_secs(secs: i64) -> Tm {
    let days = secs.div_euclid(SECS_PER_DAY);
    let secs_of_day = secs.rem_euclid(SECS_PER_DAY);
    let (year, month, mday) = civil_from_days(days);
    Tm {
        year: clamp_i32(year - 1900),
        mon: clamp_i32(month - 1),
        mday: clamp_i32(mday),
        hour: clamp_i32(secs_of_day / 3600),
        min: clamp_i32((secs_of_day / 60) % 60),
        sec: clamp_i32(secs_of_day % 60),
        yday: clamp_i32(days - days_from_civil(year, 1, 1)),
        wday: clamp_i32((days + 4).rem_euclid(7)),
    }
}

/// Equivalent of `mktime` on a UTC `tm`: normalises every field in place and
/// returns seconds since 1970-01-01T00:00:00Z.
fn mktime(tm: &mut Tm) -> i64 {
    let secs = tm.sec as i64 + 60 * (tm.min as i64 + 60 * tm.hour as i64);
    let extra_days = secs.div_euclid(SECS_PER_DAY);
    let secs_of_day = secs.rem_euclid(SECS_PER_DAY);
    let year = tm.year as i64 + 1900 + tm.mon.div_euclid(12) as i64;
    let month = tm.mon.rem_euclid(12) as i64 + 1;
    let days = days_from_civil(year, month, 1) + tm.mday as i64 - 1 + extra_days;
    *tm = tm_from_unix_secs(days * SECS_PER_DAY + secs_of_day);
    days * SECS_PER_DAY + secs_of_day
}

fn now_unix_ms() -> i64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(d) => i64::try_from(d.as_millis()).unwrap_or(i64::MAX),
        Err(e) => i64::try_from(e.duration().as_millis())
            .map(|ms| -ms)
            .unwrap_or(i64::MIN),
    }
}

fn quote_count(substring: &str) -> usize {
    let bytes = substring.as_bytes();
    let mut count = 0;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\'' {
            count += 1;
            if i + 1 < bytes.len() && bytes[i + 1] == b'\'' {
                i += 1;
            }
        }
        i += 1;
    }
    count
}

/// `std::stoi` on an ASCII byte slice: leading whitespace, optional sign, digits.
fn stoi(bytes: &[u8]) -> Result<i32, ParseError> {
    let is_space = |b: u8| matches!(b, b' ' | b'\t' | b'\n' | 0x0B | 0x0C | b'\r');
    let mut i = 0;
    while i < bytes.len() && is_space(bytes[i]) {
        i += 1;
    }
    let mut negative = false;
    if i < bytes.len() && (bytes[i] == b'+' || bytes[i] == b'-') {
        negative = bytes[i] == b'-';
        i += 1;
    }
    let digits_start = i;
    let mut value: i64 = 0;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        value = value * 10 + i64::from(bytes[i] - b'0');
        if value > i64::from(i32::MAX) + 1 {
            return Err(ParseError::NumberOverflow);
        }
        i += 1;
    }
    if i == digits_start {
        return Err(ParseError::InvalidNumber);
    }
    if negative {
        value = -value;
    }
    i32::try_from(value).map_err(|_| ParseError::NumberOverflow)
}

#[derive(Clone, Copy)]
enum Field {
    Year,
    Month,
    Day,
    Hours,
    Minutes,
    Seconds,
    Milliseconds,
}

impl Field {
    fn width(self) -> usize {
        match self {
            Field::Year => 4,
            Field::Milliseconds => 3,
            _ => 2,
        }
    }

    fn apply(self, date: &mut Date, value: i32) {
        match self {
            Field::Year => date.set_year(value),
            // Months in the date string are 1-based; tm_mon is 0-based.
            Field::Month => date.set_month(value.wrapping_sub(1)),
            Field::Day => date.set_date(value),
            Field::Hours => date.set_hours(value),
            Field::Minutes => date.set_minutes(value),
            Field::Seconds => date.set_seconds(value),
            Field::Milliseconds => date.set_milliseconds(value),
        }
    }
}

const FIELDS: [(Field, &str); 8] = [
    (Field::Year, "yyyy"),
    (Field::Year, "YYYY"),
    (Field::Month, "MM"),
    (Field::Day, "dd"),
    (Field::Hours, "HH"),
    (Field::Minutes, "mm"),
    (Field::Seconds, "ss"),
    (Field::Milliseconds, "SSS"),
];

impl Default for Date {
    fn default() -> Self {
        Date::new()
    }
}

impl Date {
    /// Current time, with the fields split in UTC (the C++ constructor uses `localtime_r`).
    pub fn new() -> Date {
        Date::from_timestamp_ms(now_unix_ms())
    }

    /// Splits `timestamp_ms` (milliseconds since the epoch) into UTC fields.
    /// Like the C++ constructor, the seconds part truncates toward zero and the
    /// remainder keeps the sign, so negative timestamps yield negative `millis`.
    pub fn from_timestamp_ms(timestamp_ms: i64) -> Date {
        Date::from_timestamp_ms_with_offset(timestamp_ms, 0)
    }

    /// Splits `timestamp_ms` as wall-clock time at `utc_offset_secs` east of UTC.
    pub fn from_timestamp_ms_with_offset(timestamp_ms: i64, utc_offset_secs: i64) -> Date {
        let time_sec = timestamp_ms / 1000 + utc_offset_secs;
        Date {
            tm: tm_from_unix_secs(time_sec),
            millis: (timestamp_ms % 1000) as i32,
        }
    }

    /// `GetFullYear`: `tm_year + 1900`.
    pub fn full_year(&self) -> i32 {
        self.tm.year.wrapping_add(1900)
    }

    /// `GetMonth`: 0-based month, exactly as `tm_mon` (0 = January).
    pub fn month(&self) -> i32 {
        self.tm.mon
    }

    /// `GetDate`: day of month.
    pub fn date(&self) -> i32 {
        self.tm.mday
    }

    /// `GetDateOfYear`: 1-based day of year (`tm_yday + 1`).
    pub fn date_of_year(&self) -> i32 {
        self.tm.yday.wrapping_add(1)
    }

    /// `GetDateOfWeek`: 1-based day of week (`tm_wday + 1`), Sunday = 1.
    pub fn date_of_week(&self) -> i32 {
        self.tm.wday.wrapping_add(1)
    }

    pub fn hours(&self) -> i32 {
        self.tm.hour
    }

    pub fn minutes(&self) -> i32 {
        self.tm.min
    }

    pub fn seconds(&self) -> i32 {
        self.tm.sec
    }

    pub fn milliseconds(&self) -> i32 {
        self.millis
    }

    /// `GetTime`: milliseconds since the epoch in UTC. Normalises the fields
    /// like `mktime` does. Use [`Date::time_with_offset`] for local time.
    pub fn time(&mut self) -> i64 {
        self.time_with_offset(0)
    }

    /// `GetTime` against a fixed UTC offset: the stored fields are interpreted as
    /// wall-clock time `utc_offset_secs` east of UTC.
    pub fn time_with_offset(&mut self, utc_offset_secs: i64) -> i64 {
        mktime(&mut self.tm) * 1000 - utc_offset_secs * 1000 + i64::from(self.millis)
    }

    /// `SetYear`: `tm_year = year - 1900`.
    pub fn set_year(&mut self, year: i32) {
        self.tm.year = year.wrapping_sub(1900);
    }

    /// `SetFullYear`: identical to [`Date::set_year`] in the C++ source.
    pub fn set_full_year(&mut self, year: i32) {
        self.set_year(year);
    }

    /// `SetMonth`: stores `month` as `tm_mon` without validation (0 = January;
    /// 13 normalises to January of the next year on the next `time()` call).
    pub fn set_month(&mut self, month: i32) {
        self.tm.mon = month;
    }

    /// `SetDate`: stores the day of month without validation.
    pub fn set_date(&mut self, date: i32) {
        self.tm.mday = date;
    }

    /// `SetDateOfYear`: writes `tm_yday = date - 1` only. It does not move the
    /// date, and the next `time()` call recomputes the field from year/month/day.
    pub fn set_date_of_year(&mut self, date: i32) {
        self.tm.yday = date.wrapping_sub(1);
    }

    /// `SetDateOfWeek`: writes `tm_wday = date - 1` only; recomputed by `time()`.
    pub fn set_date_of_week(&mut self, date: i32) {
        self.tm.wday = date.wrapping_sub(1);
    }

    pub fn set_hours(&mut self, hour: i32) {
        self.tm.hour = hour;
    }

    pub fn set_minutes(&mut self, min: i32) {
        self.tm.min = min;
    }

    pub fn set_seconds(&mut self, sec: i32) {
        self.tm.sec = sec;
    }

    /// `SetMilliseconds`: whole seconds carry into `tm_sec`, the remainder (which
    /// keeps the sign of `num`) is stored as milliseconds.
    pub fn set_milliseconds(&mut self, num: i32) {
        self.tm.sec = self.tm.sec.wrapping_add(num / 1000);
        self.millis = num % 1000;
    }

    /// `Now()`: an instance method in C++ that returns this date's timestamp.
    pub fn now(&mut self) -> i64 {
        self.time()
    }

    /// Parses `date_str` according to `format_str`, setting only the fields found.
    ///
    /// Recognised tokens: `yyyy`/`YYYY`, `MM`, `dd`, `HH`, `mm`, `ss`, `SSS`.
    /// Each field is located by its token position in the format string minus the
    /// number of quote characters before it (`'text'` is literal text, `''` is a
    /// literal quote), then parsed with `std::stoi` semantics (leading digits,
    /// trailing garbage ignored). `MM` is converted from 1-based to 0-based.
    pub fn parse(&mut self, date_str: &str, format_str: &str) -> Result<(), ParseError> {
        let date = date_str.as_bytes();
        let format = format_str.as_bytes();
        for (field, token) in FIELDS {
            let Some(mut pos) = find_subslice(format, token.as_bytes()) else {
                continue;
            };
            // Every quote counts at most once, so the count never exceeds `pos`.
            pos -= quote_count(&format_str[..pos]);
            if pos > date.len() {
                return Err(ParseError::UnexpectedEnd);
            }
            let end = pos.saturating_add(field.width()).min(date.len());
            let value = stoi(&date[pos..end])?;
            field.apply(self, value);
        }
        Ok(())
    }
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    (0..=haystack.len() - needle.len()).find(|&i| &haystack[i..i + needle.len()] == needle)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread::sleep;
    use std::time::Duration;

    fn utc(year: i32, month: i32, day: i32, hour: i32, min: i32, sec: i32, millis: i32) -> Date {
        let mut date = Date::from_timestamp_ms(0);
        date.set_full_year(year);
        date.set_month(month);
        date.set_date(day);
        date.set_hours(hour);
        date.set_minutes(min);
        date.set_seconds(sec);
        date.set_milliseconds(millis);
        date
    }

    fn ymdhms(date: &mut Date) -> (i32, i32, i32, i32, i32, i32) {
        (
            date.full_year(),
            date.month(),
            date.date(),
            date.hours(),
            date.minutes(),
            date.seconds(),
        )
    }

    #[test]
    fn epoch_is_thursday() {
        let mut date = Date::from_timestamp_ms(0);
        assert_eq!(date.time(), 0);
        assert_eq!(ymdhms(&mut date), (1970, 0, 1, 0, 0, 0));
        assert_eq!(date.date_of_year(), 1);
        assert_eq!(date.date_of_week(), 5);
        assert_eq!(date.milliseconds(), 0);
    }

    #[test]
    fn timestamp_round_trips() {
        for ts in [
            0_i64,
            1,
            999,
            1000,
            1_709_647_629_000,
            2_147_483_647_000,
            4_102_444_800_000,
        ] {
            assert_eq!(Date::from_timestamp_ms(ts).time(), ts);
        }
        // C++ truncates the seconds and keeps the remainder's sign.
        let mut date = Date::from_timestamp_ms(-1500);
        assert_eq!(date.time(), -1500);
        assert_eq!(ymdhms(&mut date), (1969, 11, 31, 23, 59, 59));
        assert_eq!(date.milliseconds(), -500);
    }

    #[test]
    fn utc_offset_round_trips() {
        let offset = 8 * 3600;
        let mut date = Date::from_timestamp_ms_with_offset(0, offset);
        assert_eq!(ymdhms(&mut date), (1970, 0, 1, 8, 0, 0));
        assert_eq!(date.time(), offset * 1000);
        assert_eq!(date.time_with_offset(offset), 0);
    }

    #[test]
    fn leap_years() {
        assert!(is_leap_year(2024));
        assert!(is_leap_year(2000));
        assert!(!is_leap_year(2023));
        assert!(!is_leap_year(1900));
        assert_eq!(days_in_month(2024, 1), 29);
        assert_eq!(days_in_month(1900, 1), 28);
        assert_eq!(days_in_month(2024, 3), 30);
        assert_eq!(days_in_month(2024, 0), 31);

        let mut date = utc(2024, 1, 29, 12, 0, 0, 0);
        assert_eq!(date.time(), 1_709_208_000_000);
        assert_eq!(date.date_of_year(), 60);
        assert_eq!(ymdhms(&mut date), (2024, 1, 29, 12, 0, 0));

        let mut date = utc(2023, 1, 29, 0, 0, 0, 0);
        date.time();
        assert_eq!(ymdhms(&mut date), (2023, 2, 1, 0, 0, 0));
    }

    #[test]
    fn month_overflow() {
        let mut date = utc(2024, 0, 15, 0, 0, 0, 0);
        date.set_month(12);
        date.time();
        assert_eq!(ymdhms(&mut date), (2025, 0, 15, 0, 0, 0));

        let mut date = utc(2024, 0, 15, 0, 0, 0, 0);
        date.set_month(13);
        date.time();
        assert_eq!(ymdhms(&mut date), (2025, 1, 15, 0, 0, 0));

        let mut date = utc(2024, 0, 15, 0, 0, 0, 0);
        date.set_month(-1);
        date.time();
        assert_eq!(ymdhms(&mut date), (2023, 11, 15, 0, 0, 0));

        let mut date = utc(2024, 0, 15, 0, 0, 0, 0);
        date.set_month(-13);
        date.time();
        assert_eq!(ymdhms(&mut date), (2022, 11, 15, 0, 0, 0));

        // SetYear and SetFullYear are the same in C++.
        let mut a = utc(2024, 5, 15, 0, 0, 0, 0);
        let mut b = a.clone();
        a.set_year(1999);
        b.set_full_year(1999);
        assert_eq!(a, b);
    }

    #[test]
    fn day_overflow() {
        // January has 31 days in 2024.
        let mut date = utc(2024, 0, 1, 0, 0, 0, 0);
        date.set_date(32);
        date.time();
        assert_eq!(ymdhms(&mut date), (2024, 1, 1, 0, 0, 0));

        let mut date = utc(2024, 1, 1, 0, 0, 0, 0);
        date.set_date(0);
        date.time();
        assert_eq!(ymdhms(&mut date), (2024, 0, 31, 0, 0, 0));

        let mut date = utc(2024, 0, 1, 0, 0, 0, 0);
        date.set_date(-1);
        date.time();
        assert_eq!(ymdhms(&mut date), (2023, 11, 30, 0, 0, 0));

        let mut date = utc(2024, 0, 1, 0, 0, 0, 0);
        date.set_date(367);
        date.time();
        // 2024 is a leap year: 366 days, so day 367 is January 1, 2025.
        assert_eq!(ymdhms(&mut date), (2025, 0, 1, 0, 0, 0));
    }

    #[test]
    fn time_overflow_and_milliseconds() {
        let mut date = utc(2024, 0, 1, 0, 0, 0, 0);
        date.set_hours(25);
        date.time();
        assert_eq!(ymdhms(&mut date), (2024, 0, 2, 1, 0, 0));

        let mut date = utc(2024, 0, 1, 0, 0, 0, 0);
        date.set_minutes(-5);
        date.time();
        assert_eq!(ymdhms(&mut date), (2023, 11, 31, 23, 55, 0));

        let mut date = utc(2024, 0, 1, 0, 0, 0, 0);
        date.set_seconds(90);
        date.time();
        assert_eq!(ymdhms(&mut date), (2024, 0, 1, 0, 1, 30));

        let mut date = utc(2024, 0, 1, 0, 0, 30, 0);
        date.set_milliseconds(1500);
        assert_eq!((date.seconds(), date.milliseconds()), (31, 500));
        date.set_milliseconds(999);
        assert_eq!((date.seconds(), date.milliseconds()), (31, 999));
        date.set_milliseconds(-500);
        assert_eq!((date.seconds(), date.milliseconds()), (31, -500));
        date.set_milliseconds(123_456);
        assert_eq!((date.seconds(), date.milliseconds()), (154, 456));
    }

    #[test]
    fn day_of_year_and_week() {
        let mut date = utc(2024, 2, 1, 0, 0, 0, 0);
        assert_eq!(date.time(), 1_709_251_200_000);
        assert_eq!(date.date_of_year(), 61);
        assert_eq!(date.date_of_week(), 6);

        let mut date = utc(2024, 11, 31, 0, 0, 0, 0);
        date.time();
        assert_eq!(date.date_of_year(), 366);
        assert_eq!(date.date_of_week(), 3);

        let mut date = utc(2026, 11, 2, 0, 0, 0, 0);
        date.time();
        assert_eq!(date.date_of_week(), 4);

        // SetDateOfYear / SetDateOfWeek only write the tm fields; time() recomputes them.
        let mut date = utc(2024, 2, 1, 0, 0, 0, 0);
        date.set_date_of_year(100);
        date.set_date_of_week(1);
        assert_eq!((date.date_of_year(), date.date_of_week()), (100, 1));
        date.time();
        assert_eq!((date.date_of_year(), date.date_of_week()), (61, 6));
        assert_eq!(ymdhms(&mut date), (2024, 2, 1, 0, 0, 0));
    }

    #[test]
    fn parse_plain_format() {
        let mut date = Date::from_timestamp_ms(0);
        date.parse("2024-01-15 10:20:30", "yyyy-MM-dd HH:mm:ss")
            .unwrap();
        assert_eq!(ymdhms(&mut date), (2024, 0, 15, 10, 20, 30));
        assert_eq!(date.time(), 1_705_314_030_000);

        let mut date = Date::from_timestamp_ms(0);
        date.parse("05/06/2024 08:09:10.123", "dd/MM/yyyy HH:mm:ss.SSS")
            .unwrap();
        assert_eq!(ymdhms(&mut date), (2024, 5, 5, 8, 9, 10));
        assert_eq!(date.milliseconds(), 123);

        let mut date = Date::from_timestamp_ms(0);
        date.parse("20240102", "YYYYMMdd").unwrap();
        assert_eq!(ymdhms(&mut date), (2024, 0, 2, 0, 0, 0));
    }

    #[test]
    fn parse_quoted_literals() {
        let mut date = Date::from_timestamp_ms(0);
        date.parse("Date:2024-05-06", "'Date:'yyyy-MM-dd").unwrap();
        assert_eq!(ymdhms(&mut date), (2024, 4, 6, 0, 0, 0));

        let mut date = Date::from_timestamp_ms(0);
        date.parse("2024-01-15T10:20:30", "yyyy-MM-dd'T'HH:mm:ss")
            .unwrap();
        assert_eq!(ymdhms(&mut date), (2024, 0, 15, 10, 20, 30));

        // '' is a literal quote: one quote is removed from the formatted string.
        let mut date = Date::from_timestamp_ms(0);
        date.parse("2024'05", "yyyy''MM").unwrap();
        assert_eq!(ymdhms(&mut date), (2024, 4, 1, 0, 0, 0));

        // Leading quoted text is skipped.
        let mut date = Date::from_timestamp_ms(0);
        date.parse("at 2024-03", "'at 'yyyy-MM").unwrap();
        assert_eq!(ymdhms(&mut date), (2024, 2, 1, 0, 0, 0));

        // The C++ find() ignores quoting, so a token inside quotes is still matched.
        let mut date = Date::from_timestamp_ms(0);
        assert_eq!(
            date.parse("yyyy 2024-03", "'yyyy 'yyyy-MM"),
            Err(ParseError::InvalidNumber)
        );
    }

    #[test]
    fn parse_only_touches_present_fields_and_ignores_trailing_garbage() {
        let mut date = utc(2000, 6, 1, 5, 6, 7, 8);
        date.parse("12h 25m", "HH'h' mm'm'").unwrap();
        assert_eq!(ymdhms(&mut date), (2000, 6, 1, 12, 25, 7));
        assert_eq!(date.milliseconds(), 8);
    }

    #[test]
    fn parse_errors() {
        let mut date = Date::from_timestamp_ms(0);
        assert_eq!(date.parse("abcd", "yyyy"), Err(ParseError::InvalidNumber));
        assert_eq!(date.parse("", "yyyy"), Err(ParseError::InvalidNumber));
        assert_eq!(
            date.parse("20", "yyyy-MM-dd"),
            Err(ParseError::UnexpectedEnd)
        );
        // Only `width` characters are taken, like std::string::substr(pos, n).
        date.parse("99999999999", "yyyy").unwrap();
        assert_eq!(date.full_year(), 9999);
    }

    #[test]
    fn now_matches_system_clock_and_is_monotonic() {
        let before = now_unix_ms();
        let mut first = Date::new();
        let t1 = first.now();
        sleep(Duration::from_millis(5));
        let mut second = Date::new();
        let t2 = second.now();
        let after = now_unix_ms();

        assert!(t1 >= before - 1000 && t1 <= after + 1000);
        assert!(t2 >= t1);
        assert!(t2 - t1 <= 60_000);
        assert_eq!(t2, second.time());
    }
}
