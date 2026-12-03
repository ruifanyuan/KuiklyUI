//! `expand/modules/calendar/KRCalendarModule.{h,cpp}` on top of
//! `kr_datetime::Date` (the `KRDate` port).
//!
//! `KRDate` used `localtime_r` / `mktime`; `kr_datetime::Date` keeps the
//! fields in UTC, so this module converts through the local UTC offset of
//! the instant (`tm_gmtoff`) to keep the wall-clock results identical.

use std::time::{SystemTime, UNIX_EPOCH};

use kr_core::callback::RenderCallback;
use kr_core::host::{Module, RootPtr};
use kr_core::value::{self, Arg};
use kr_datetime::Date;
use kr_json::Json;

use crate::base::utf16;

pub const NAME: &str = "KRCalendarModule";
const METHOD_CURRENT_TIMESTAMP: &str = "method_cur_timestamp";
const METHOD_GET_FIELD: &str = "method_get_field";
const METHOD_GET_TIME_IN_MILLIS: &str = "method_get_time_in_millis";
const METHOD_FORMAT: &str = "method_format";
const METHOD_PARSE_FORMAT: &str = "method_parse_format";

/// `ICalendar` field ids.
const FIELD_YEAR: i64 = 1;
const FIELD_MONTH: i64 = 2;
const FIELD_DAY_OF_MONTH: i64 = 5;
const FIELD_DAY_OF_YEAR: i64 = 6;
const FIELD_DAY_OF_WEEK: i64 = 7;
const FIELD_HOUR_OF_DAY: i64 = 11;
const FIELD_MINUS: i64 = 12;
const FIELD_SECOND: i64 = 13;
const FIELD_MILLISECOND: i64 = 14;

fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// UTC offset of the local time zone at `unix_secs` (seconds east of UTC).
fn local_offset_secs(unix_secs: i64) -> i64 {
    // SAFETY: `localtime_r` fills a zeroed `tm` for the given `time_t`; the
    // result is read before any other call can touch the static zone state.
    unsafe {
        let t = unix_secs as _;
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&t, &mut tm).is_null() {
            return 0;
        }
        tm.tm_gmtoff as i64
    }
}

/// `util::Date(timestamp)`: the timestamp split into local wall-clock fields.
pub fn local_date(timestamp_ms: i64) -> Date {
    let offset = local_offset_secs(timestamp_ms.div_euclid(1000));
    Date::from_timestamp_ms_with_offset(timestamp_ms, offset)
}

/// `Date::GetTime()`: the stored (local) fields as a UTC timestamp, with
/// `mktime` normalisation.
pub fn local_millis(date: &mut Date) -> i64 {
    let estimate = date.time();
    let offset = local_offset_secs(estimate.div_euclid(1000));
    date.time_with_offset(offset)
}

/// Parses `{"timeMillis": n, "operations": "[{\"opt\":\"add\",\"field\":2,\"value\":1}]"}`
/// and applies the operations (`operations` is a JSON string holding a JSON
/// array of JSON strings, exactly as the Kotlin side sends it).
fn apply_operations(param: &Json, mut date: Date) -> Date {
    let Some(ops_text) = param
        .as_ref()
        .get("operations")
        .map(|v| v.to_string_lossy())
    else {
        return date;
    };
    let Ok(ops) = Json::parse(&ops_text) else {
        return date;
    };
    for i in 0..ops.as_ref().size() {
        let Some(op_text) = ops.as_ref().at(i).map(|v| v.to_string_lossy()) else {
            continue;
        };
        date = cal_date(&date, &op_text);
    }
    date
}

/// `CalDate`: `{"opt": "set"|"add", "value": n, "field": f}`. An unknown
/// `opt` yields the current time (`util::Date()` in C++).
pub fn cal_date(date: &Date, op_json: &str) -> Date {
    let invalid = || local_date(now_millis());
    let Ok(op) = Json::parse(op_json) else {
        return invalid();
    };
    let get = |key: &str| {
        op.as_ref()
            .get(key)
            .map(|v| v.to_double(0.0) as i64)
            .unwrap_or(0)
    };
    let opt = op
        .as_ref()
        .get("opt")
        .map(|v| v.to_string_lossy())
        .unwrap_or_default();
    let is_set = opt == "set";
    if !is_set && opt != "add" {
        return invalid();
    }
    let value = get("value") as i32;
    let mut new_date = date.clone();
    let base = |current: i32| if is_set { 0 } else { current };
    match get("field") {
        FIELD_YEAR => new_date.set_full_year(base(date.full_year()) + value),
        FIELD_MONTH => new_date.set_month(base(date.month()) + value),
        FIELD_DAY_OF_MONTH => new_date.set_date(base(date.date()) + value),
        FIELD_DAY_OF_YEAR => new_date.set_date_of_year(base(date.date_of_year()) + value),
        FIELD_DAY_OF_WEEK => new_date.set_date_of_week(base(date.date_of_week()) + value),
        FIELD_HOUR_OF_DAY => new_date.set_hours(base(date.hours()) + value),
        FIELD_MINUS => new_date.set_minutes(base(date.minutes()) + value),
        FIELD_SECOND => new_date.set_seconds(base(date.seconds()) + value),
        FIELD_MILLISECOND => new_date.set_milliseconds(base(date.milliseconds()) + value),
        _ => {}
    }
    new_date
}

fn field_value(date: &Date, field: i64) -> Option<String> {
    Some(
        match field {
            FIELD_YEAR => date.full_year(),
            FIELD_MONTH => date.month(),
            FIELD_DAY_OF_MONTH => date.date(),
            FIELD_DAY_OF_YEAR => date.date_of_year(),
            FIELD_DAY_OF_WEEK => date.date_of_week(),
            FIELD_HOUR_OF_DAY => date.hours(),
            FIELD_MINUS => date.minutes(),
            FIELD_SECOND => date.seconds(),
            FIELD_MILLISECOND => date.milliseconds(),
            _ => return None,
        }
        .to_string(),
    )
}

/// `ZeroPadded`.
pub fn zero_padded(num: i32, digits: usize) -> String {
    let s = format!("0000{num}");
    s[s.len().saturating_sub(digits)..].to_owned()
}

/// `Replace`: replaces the first occurrence only.
fn replace_first(s: &mut String, pattern: &str, replacement: &str) {
    if let Some(pos) = s.find(pattern) {
        s.replace_range(pos..pos + pattern.len(), replacement);
    }
}

/// `Format`: token substitution plus quote removal (`'text'` literal, `''` a
/// literal quote).
pub fn format(date: &Date, format_str: &str) -> String {
    let mut result = format_str.to_owned();
    replace_first(&mut result, "yyyy", &zero_padded(date.full_year(), 4));
    replace_first(&mut result, "YYYY", &zero_padded(date.full_year(), 4));
    replace_first(&mut result, "MM", &zero_padded(date.month() + 1, 2));
    replace_first(&mut result, "dd", &zero_padded(date.date(), 2));
    replace_first(&mut result, "HH", &zero_padded(date.hours(), 2));
    replace_first(&mut result, "mm", &zero_padded(date.minutes(), 2));
    replace_first(&mut result, "ss", &zero_padded(date.seconds(), 2));
    replace_first(&mut result, "SSS", &zero_padded(date.milliseconds(), 3));

    let mut out = String::with_capacity(result.len());
    let mut chars = result.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\'' && chars.peek() == Some(&'\'') {
            chars.next();
            out.push('\'');
        } else if c != '\'' {
            out.push(c);
        }
    }
    out
}

/// Parses `date_str` with `format_str` into a fresh local date.
pub fn parse(date_str: &str, format_str: &str) -> i64 {
    let mut date = local_date(now_millis());
    // C++ throws out of `std::stoi` on a malformed field; the Rust port keeps
    // the fields parsed so far instead.
    let _ = date.parse(date_str, format_str);
    local_millis(&mut date)
}

/// Dispatches a `KRCalendarModule` method; every result is a UTF-16 string.
pub fn call(method: &str, params: &str) -> Json {
    let param = Json::parse(params).unwrap_or_else(|_| Json::object());
    let time_millis = param
        .as_ref()
        .get("timeMillis")
        .map(|v| v.to_double(0.0) as i64)
        .unwrap_or(0);
    let result = match method {
        METHOD_CURRENT_TIMESTAMP => return utf16(&now_millis().to_string()),
        METHOD_GET_FIELD => {
            let mut date = apply_operations(&param, local_date(time_millis));
            local_millis(&mut date);
            let field = param
                .as_ref()
                .get("field")
                .map(|v| v.to_double(0.0) as i64)
                .unwrap_or(0);
            field_value(&date, field).unwrap_or_default()
        }
        METHOD_GET_TIME_IN_MILLIS => {
            let mut date = apply_operations(&param, local_date(time_millis));
            local_millis(&mut date).to_string()
        }
        METHOD_FORMAT => {
            let format_str = param
                .as_ref()
                .get("format")
                .map(|v| v.to_string_lossy())
                .unwrap_or_default();
            format(&local_date(time_millis), &format_str)
        }
        METHOD_PARSE_FORMAT => {
            let formatted = param
                .as_ref()
                .get("formattedTime")
                .map(|v| v.to_string_lossy())
                .unwrap_or_default();
            let format_str = param
                .as_ref()
                .get("format")
                .map(|v| v.to_string_lossy())
                .unwrap_or_default();
            parse(&formatted, &format_str).to_string()
        }
        _ => return utf16(""),
    };
    utf16(&result)
}

pub struct CalendarModule;

impl Module for CalendarModule {
    fn set_root_view(&self, _root: RootPtr, _instance_id: &str) {}
    fn set_module_name(&self, _name: &str) {}
    fn call_method(
        &self,
        _sync: bool,
        method: &str,
        params: Arg<'_>,
        _callback: Option<RenderCallback>,
        _callback_keep_alive: bool,
    ) -> Option<Json> {
        Some(call(method, &value::to_string(params)))
    }
    fn will_destroy(&self) {}
    fn on_destroy(&self) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(ms: i64) -> Date {
        // Fixed +08:00 so the tests do not depend on the host zone.
        Date::from_timestamp_ms_with_offset(ms, 8 * 3600)
    }

    #[test]
    fn format_pads_and_strips_quotes() {
        let d = date(1_700_000_000_000);
        assert_eq!(
            format(&d, "yyyy-MM-dd HH:mm:ss.SSS"),
            "2023-11-15 06:13:20.000"
        );
        assert_eq!(format(&d, "'on' yyyy ''day''"), "on 2023 'day'");
        assert_eq!(zero_padded(7, 3), "007");
        assert_eq!(zero_padded(2023, 4), "2023");
    }

    #[test]
    fn cal_date_sets_and_adds() {
        let d = date(0);
        let set_month = cal_date(&d, r#"{"opt":"set","field":2,"value":11}"#);
        assert_eq!(set_month.month(), 11);
        let add_month = cal_date(&d, r#"{"opt":"add","field":2,"value":1}"#);
        assert_eq!(add_month.month(), 1);
        let bad = cal_date(&d, r#"{"opt":"x","field":2,"value":1}"#);
        assert_eq!(bad.full_year(), local_date(now_millis()).full_year());
    }

    #[test]
    fn get_field_normalises_overflowing_fields() {
        let out = call(
            METHOD_GET_FIELD,
            r#"{"timeMillis":0,"operations":"[{\"opt\":\"set\",\"field\":2,\"value\":35}]","field":1}"#,
        );
        // month 35 of 1970 -> 1972-12; reported in the local zone.
        let year = out.as_ref().to_string_lossy().parse::<i32>().unwrap();
        assert!((1972..=1973).contains(&year), "got {year}");
    }

    #[test]
    fn get_time_millis_round_trips_through_parse() {
        let millis = 1_700_000_000_123;
        let formatted = format(&date(millis), "yyyy-MM-dd HH:mm:ss.SSS");
        let out = call(
            METHOD_PARSE_FORMAT,
            &format!(r#"{{"formattedTime":"{formatted}","format":"yyyy-MM-dd HH:mm:ss.SSS"}}"#),
        );
        let parsed: i64 = out.as_ref().to_string_lossy().parse().unwrap();
        // Parsed as local wall-clock; `date()` used +08:00, so the result
        // equals the input when the host zone is +08:00, otherwise it shifts
        // by the zone difference but keeps the milliseconds.
        assert_eq!(parsed % 1000, 123);
        assert_eq!((parsed - millis).abs() % 3_600_000, 0);
    }

    #[test]
    fn unknown_method_returns_an_empty_utf16_string() {
        let out = call("nope", "{}");
        assert_eq!(out.as_ref().to_string_lossy(), "");
        assert!(matches!(out.as_ref().ty(), kr_json::JsonType::Utf16String));
    }
}
