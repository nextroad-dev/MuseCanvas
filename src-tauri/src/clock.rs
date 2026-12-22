//! Dynamic local date & time context provider (Agent D).
//!
//! Sampled fresh from the device clock on every new send or retry, and reused across
//! every iteration of that turn's tool loop so all tool calls share one consistent
//! time anchor. Never persisted into permanent instructions, message history, or memory.

use chrono::{Datelike, Duration, Local, NaiveDate, Offset, Timelike};
use std::sync::Mutex;

/// Immutable snapshot of the device's local date, time, UTC offset, and optional IANA timezone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalDateTimeSnapshot {
    pub date: String,
    pub time: String,
    pub weekday: String,
    pub utc_offset: String,
    pub timezone_name: Option<String>,
    pub iso_rfc3339: String,
    pub year: i32,
    pub month: u32,
    pub day: u32,
}

impl LocalDateTimeSnapshot {
    /// Builds a snapshot from explicit civil calendar components (useful for tests).
    #[allow(clippy::too_many_arguments)]
    pub fn from_parts(
        year: i32,
        month: u32,
        day: u32,
        hour: u32,
        minute: u32,
        second: u32,
        utc_offset_seconds: i32,
        timezone_name: Option<String>,
    ) -> Self {
        let naive_date = NaiveDate::from_ymd_opt(year, month, day)
            .expect("invalid calendar date passed to LocalDateTimeSnapshot::from_parts");
        let weekday = weekday_label_zh(naive_date.weekday()).to_owned();
        let offset = format_utc_offset(utc_offset_seconds);
        let date = format!("{year:04}-{month:02}-{day:02}");
        let time = format!("{hour:02}:{minute:02}:{second:02}");
        let iso_rfc3339 = format!("{date}T{time}{offset}");
        Self {
            date,
            time,
            weekday,
            utc_offset: offset,
            timezone_name,
            iso_rfc3339,
            year,
            month,
            day,
        }
    }

    pub fn naive_date(&self) -> Option<NaiveDate> {
        NaiveDate::from_ymd_opt(self.year, self.month, self.day)
    }
}

pub trait Clock: Send + Sync {
    fn now(&self) -> LocalDateTimeSnapshot;
}

/// Real device clock using `chrono::Local` and OS timezone name via `iana-time-zone`.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> LocalDateTimeSnapshot {
        let dt = Local::now();
        let offset_secs = dt.offset().fix().local_minus_utc();
        let timezone_name = iana_time_zone::get_timezone()
            .ok()
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        LocalDateTimeSnapshot::from_parts(
            dt.year(),
            dt.month(),
            dt.day(),
            dt.hour(),
            dt.minute(),
            dt.second(),
            offset_secs,
            timezone_name,
        )
    }
}

/// Deterministic, replaceable clock for unit and integration tests.
pub struct FixedClock {
    current: Mutex<LocalDateTimeSnapshot>,
}

impl FixedClock {
    pub fn new(snapshot: LocalDateTimeSnapshot) -> Self {
        Self {
            current: Mutex::new(snapshot),
        }
    }

    pub fn set(&self, snapshot: LocalDateTimeSnapshot) {
        if let Ok(mut guard) = self.current.lock() {
            *guard = snapshot;
        }
    }
}

impl Clock for FixedClock {
    fn now(&self) -> LocalDateTimeSnapshot {
        self.current
            .lock()
            .expect("fixed clock lock poisoned")
            .clone()
    }
}

fn format_utc_offset(total_seconds: i32) -> String {
    let sign = if total_seconds >= 0 { '+' } else { '-' };
    let abs = total_seconds.unsigned_abs();
    let hours = abs / 3600;
    let minutes = (abs % 3600) / 60;
    format!("{sign}{hours:02}:{minutes:02}")
}

fn weekday_label_zh(weekday: chrono::Weekday) -> &'static str {
    match weekday {
        chrono::Weekday::Mon => "星期一",
        chrono::Weekday::Tue => "星期二",
        chrono::Weekday::Wed => "星期三",
        chrono::Weekday::Thu => "星期四",
        chrono::Weekday::Fri => "星期五",
        chrono::Weekday::Sat => "星期六",
        chrono::Weekday::Sun => "星期日",
    }
}

fn days_in_month(year: i32, month: u32) -> u32 {
    let (next_year, next_month) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    let first_next = NaiveDate::from_ymd_opt(next_year, next_month, 1).expect("valid next month");
    let first_cur = NaiveDate::from_ymd_opt(year, month, 1).expect("valid current month");
    (first_next - first_cur).num_days() as u32
}

/// Pre-computed calendar anchor ranges derived purely from the snapshot's local date.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelativeDateAnchors {
    pub today: String,
    pub yesterday: String,
    pub tomorrow: String,
    pub last_7_days_start: String,
    pub last_7_days_end: String,
    pub current_month_label: String,
    pub current_month_start: String,
    pub current_month_end: String,
    pub prev_month_label: String,
    pub prev_month_start: String,
    pub prev_month_end: String,
    pub prev_quarter_label: String,
    pub prev_quarter_start: String,
    pub prev_quarter_end: String,
    pub current_year: i32,
    pub prev_year: i32,
}

pub fn compute_relative_anchors(now: &LocalDateTimeSnapshot) -> Option<RelativeDateAnchors> {
    let today = now.naive_date()?;
    let yesterday = today - Duration::days(1);
    let tomorrow = today + Duration::days(1);
    let last_7_days_start = today - Duration::days(6);

    let cur_month_days = days_in_month(now.year, now.month);
    let cur_month_start = NaiveDate::from_ymd_opt(now.year, now.month, 1)?;
    let cur_month_end = NaiveDate::from_ymd_opt(now.year, now.month, cur_month_days)?;

    let (prev_m_year, prev_m) = if now.month == 1 {
        (now.year - 1, 12)
    } else {
        (now.year, now.month - 1)
    };
    let prev_m_days = days_in_month(prev_m_year, prev_m);
    let prev_month_start = NaiveDate::from_ymd_opt(prev_m_year, prev_m, 1)?;
    let prev_month_end = NaiveDate::from_ymd_opt(prev_m_year, prev_m, prev_m_days)?;

    let cur_quarter = ((now.month - 1) / 3) + 1;
    let (prev_q_year, prev_q) = if cur_quarter == 1 {
        (now.year - 1, 4)
    } else {
        (now.year, cur_quarter - 1)
    };
    let prev_q_start_month = (prev_q - 1) * 3 + 1;
    let prev_q_end_month = prev_q * 3;
    let prev_q_end_day = days_in_month(prev_q_year, prev_q_end_month);
    let prev_quarter_start = NaiveDate::from_ymd_opt(prev_q_year, prev_q_start_month, 1)?;
    let prev_quarter_end = NaiveDate::from_ymd_opt(prev_q_year, prev_q_end_month, prev_q_end_day)?;

    Some(RelativeDateAnchors {
        today: today.format("%Y-%m-%d").to_string(),
        yesterday: yesterday.format("%Y-%m-%d").to_string(),
        tomorrow: tomorrow.format("%Y-%m-%d").to_string(),
        last_7_days_start: last_7_days_start.format("%Y-%m-%d").to_string(),
        last_7_days_end: today.format("%Y-%m-%d").to_string(),
        current_month_label: format!("{:04}-{:02}", now.year, now.month),
        current_month_start: cur_month_start.format("%Y-%m-%d").to_string(),
        current_month_end: cur_month_end.format("%Y-%m-%d").to_string(),
        prev_month_label: format!("{prev_m_year:04}-{prev_m:02}"),
        prev_month_start: prev_month_start.format("%Y-%m-%d").to_string(),
        prev_month_end: prev_month_end.format("%Y-%m-%d").to_string(),
        prev_quarter_label: format!("{prev_q_year:04}-Q{prev_q}"),
        prev_quarter_start: prev_quarter_start.format("%Y-%m-%d").to_string(),
        prev_quarter_end: prev_quarter_end.format("%Y-%m-%d").to_string(),
        current_year: now.year,
        prev_year: now.year - 1,
    })
}

/// Formats the dynamic per-request system note containing the current device local datetime
/// and exact calendar reference ranges. Never persisted in DB or permanent instructions.
pub fn format_time_context_note(now: &LocalDateTimeSnapshot) -> String {
    let tz_part = match now.timezone_name.as_deref() {
        Some(tz) if !tz.trim().is_empty() => format!(" ({tz})"),
        _ => String::new(),
    };
    let mut note = format!(
        "Current local device time (dynamic per-request reference; do not store in permanent instructions or memory):\n- Now: {} {} {} UTC{}{}",
        now.date, now.weekday, now.time, now.utc_offset, tz_part
    );
    if let Some(a) = compute_relative_anchors(now) {
        note.push_str(&format!(
            "\n- Yesterday: {} | Today: {} | Tomorrow: {}\n- Last 7 days: {} to {}\n- Current month: {} ({} to {})\n- Previous month: {} ({} to {})\n- Previous quarter: {} ({} to {})\n- Current year: {} | Previous year: {}",
            a.yesterday,
            a.today,
            a.tomorrow,
            a.last_7_days_start,
            a.last_7_days_end,
            a.current_month_label,
            a.current_month_start,
            a.current_month_end,
            a.prev_month_label,
            a.prev_month_start,
            a.prev_month_end,
            a.prev_quarter_label,
            a.prev_quarter_start,
            a.prev_quarter_end,
            a.current_year,
            a.prev_year,
        ));
    }
    note.push_str(
        "\n- If the user explicitly specifies another timezone, interpret relative dates in that timezone; if ambiguous, state the assumption or ask.",
    );
    note
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_clock_returns_valid_snapshot() {
        let clock = SystemClock;
        let snap = clock.now();
        assert_eq!(snap.date.len(), 10);
        assert_eq!(snap.time.len(), 8);
        assert!(snap.utc_offset.starts_with('+') || snap.utc_offset.starts_with('-'));
        assert!(snap.iso_rfc3339.contains('T'));
        let note = format_time_context_note(&snap);
        assert!(note.contains(&snap.date));
        assert!(note.contains("Previous month:"));
    }

    #[test]
    fn midnight_rollover_updates_today_yesterday_tomorrow() {
        let clock = FixedClock::new(LocalDateTimeSnapshot::from_parts(
            2026,
            12,
            19,
            23,
            59,
            59,
            8 * 3600,
            Some("Asia/Shanghai".into()),
        ));
        let before = clock.now();
        let anchors_before = compute_relative_anchors(&before).unwrap();
        assert_eq!(anchors_before.today, "2026-12-19");
        assert_eq!(anchors_before.yesterday, "2026-12-18");
        assert_eq!(anchors_before.tomorrow, "2026-12-20");

        clock.set(LocalDateTimeSnapshot::from_parts(
            2026,
            12,
            20,
            0,
            0,
            1,
            8 * 3600,
            Some("Asia/Shanghai".into()),
        ));
        let after = clock.now();
        let anchors_after = compute_relative_anchors(&after).unwrap();
        assert_eq!(anchors_after.today, "2026-12-20");
        assert_eq!(anchors_after.yesterday, "2026-12-19");
        assert_eq!(anchors_after.tomorrow, "2026-12-21");
        assert_eq!(anchors_after.last_7_days_start, "2026-12-14");
        assert_eq!(anchors_after.last_7_days_end, "2026-12-20");
    }

    #[test]
    fn january_previous_month_rolls_to_december_of_previous_year() {
        let snap = LocalDateTimeSnapshot::from_parts(
            2026,
            1,
            15,
            9,
            30,
            0,
            8 * 3600,
            Some("Asia/Shanghai".into()),
        );
        let a = compute_relative_anchors(&snap).unwrap();
        assert_eq!(a.current_month_label, "2026-01");
        assert_eq!(a.current_month_start, "2026-01-01");
        assert_eq!(a.current_month_end, "2026-01-31");
        assert_eq!(a.prev_month_label, "2025-12");
        assert_eq!(a.prev_month_start, "2025-12-01");
        assert_eq!(a.prev_month_end, "2025-12-31");
        assert_eq!(a.prev_quarter_label, "2025-Q4");
        assert_eq!(a.prev_quarter_start, "2025-10-01");
        assert_eq!(a.prev_quarter_end, "2025-12-31");
        assert_eq!(a.current_year, 2026);
        assert_eq!(a.prev_year, 2025);
        assert_eq!(a.last_7_days_start, "2026-01-09");
        assert_eq!(a.last_7_days_end, "2026-01-15");
    }

    #[test]
    fn leap_year_and_common_year_february_ranges() {
        let leap = LocalDateTimeSnapshot::from_parts(
            2024,
            3,
            1,
            12,
            0,
            0,
            0,
            Some("UTC".into()),
        );
        let a_leap = compute_relative_anchors(&leap).unwrap();
        assert_eq!(a_leap.yesterday, "2024-02-29");
        assert_eq!(a_leap.prev_month_label, "2024-02");
        assert_eq!(a_leap.prev_month_start, "2024-02-01");
        assert_eq!(a_leap.prev_month_end, "2024-02-29");

        let common = LocalDateTimeSnapshot::from_parts(
            2025,
            3,
            1,
            12,
            0,
            0,
            0,
            Some("UTC".into()),
        );
        let a_common = compute_relative_anchors(&common).unwrap();
        assert_eq!(a_common.yesterday, "2025-02-28");
        assert_eq!(a_common.prev_month_end, "2025-02-28");
    }

    #[test]
    fn dst_offset_and_timezone_switch_reflected_in_note() {
        let clock = FixedClock::new(LocalDateTimeSnapshot::from_parts(
            2026,
            3,
            8,
            1,
            30,
            0,
            -5 * 3600,
            Some("America/New_York".into()),
        ));
        let note_est = format_time_context_note(&clock.now());
        assert!(note_est.contains("UTC-05:00 (America/New_York)"));

        clock.set(LocalDateTimeSnapshot::from_parts(
            2026,
            3,
            8,
            3,
            30,
            0,
            -4 * 3600,
            Some("America/New_York".into()),
        ));
        let note_edt = format_time_context_note(&clock.now());
        assert!(note_edt.contains("UTC-04:00 (America/New_York)"));
        assert!(!note_edt.contains("UTC-05:00"));

        clock.set(LocalDateTimeSnapshot::from_parts(
            2026,
            3,
            8,
            15,
            30,
            0,
            8 * 3600,
            Some("Asia/Shanghai".into()),
        ));
        let note_cst = format_time_context_note(&clock.now());
        assert!(note_cst.contains("UTC+08:00 (Asia/Shanghai)"));
        assert!(!note_cst.contains("America/New_York"));
    }

    #[test]
    fn multi_day_long_running_app_never_keeps_stale_date() {
        let clock = FixedClock::new(LocalDateTimeSnapshot::from_parts(
            2026,
            6,
            30,
            22,
            0,
            0,
            8 * 3600,
            Some("Asia/Shanghai".into()),
        ));
        let day1 = format_time_context_note(&clock.now());
        assert!(day1.contains("2026-06-30"));
        assert!(day1.contains("2026-05 (2026-05-01 to 2026-05-31)"));

        clock.set(LocalDateTimeSnapshot::from_parts(
            2026,
            7,
            2,
            8,
            0,
            0,
            8 * 3600,
            Some("Asia/Shanghai".into()),
        ));
        let day2 = format_time_context_note(&clock.now());
        assert!(day2.contains("2026-07-02"));
        assert!(day2.contains("2026-06 (2026-06-01 to 2026-06-30)"));
        assert!(day2.contains("2026-Q2 (2026-04-01 to 2026-06-30)"));
        assert!(!day2.contains("Now: 2026-06-30"));
    }

    #[test]
    fn weekday_labels_timezone_blank_and_invalid_calendar_paths() {
        assert_eq!(weekday_label_zh(chrono::Weekday::Mon), "星期一");
        assert_eq!(weekday_label_zh(chrono::Weekday::Wed), "星期三");
        let snap = LocalDateTimeSnapshot::from_parts(
            2026,
            6,
            30,
            22,
            0,
            0,
            0,
            Some("   ".into()),
        );
        let note = format_time_context_note(&snap);
        assert!(note.contains("UTC+00:00\n"));
        assert!(!note.contains("()"));

        let mut invalid = snap.clone();
        invalid.month = 0;
        invalid.timezone_name = None;
        assert!(compute_relative_anchors(&invalid).is_none());
        let fallback = format_time_context_note(&invalid);
        assert!(!fallback.contains("Yesterday:"));
        assert!(fallback.contains("If the user explicitly specifies"));
    }
}
