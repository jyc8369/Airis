//! Reads the limits from the text `claude -p /usage` prints, for the runs where the structured limits are missing.
//! Lines look like `Current session: 29% used · 2h 46m of 5h · resets Jan 2, 10am (America/Regina)`.
//! Only lines that start with `Current ` are read. A missing or unreadable reset time leaves it empty.

use chrono::{DateTime, Datelike, Days, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc};
use chrono_tz::Tz;

/// One limit read from the text, in the terms of the structured report.
#[derive(Debug, Clone, PartialEq)]
pub struct TextLimit {
    /// `session`, `weekly_all` or `weekly_scoped`.
    pub kind: &'static str,
    /// The model or feature of a scoped weekly limit.
    pub scope: Option<String>,
    pub used_percent: f64,
    pub resets_at: Option<DateTime<Utc>>,
}

/// `now` decides the year (and the day, when only a clock time is given).
pub fn parse(text: &str, now: DateTime<Utc>) -> Vec<TextLimit> {
    text.lines().filter_map(|line| parse_line(line.trim(), now)).collect()
}

fn parse_line(line: &str, now: DateTime<Utc>) -> Option<TextLimit> {
    let (label, rest) = line.strip_prefix("Current ")?.split_once(':')?;
    let (kind, scope) = match label.trim() {
        "session" => ("session", None),
        "week" => ("weekly_all", None),
        other => {
            let what = other.strip_prefix("week (")?.strip_suffix(')')?;
            if what == "all models" {
                ("weekly_all", None)
            } else {
                ("weekly_scoped", Some(what.strip_suffix(" only").unwrap_or(what).to_owned()))
            }
        }
    };
    let mut used = None;
    let mut resets_at = None;
    for part in rest.split('·').map(str::trim) {
        if let Some(number) = part.strip_suffix("% used") {
            used = number.trim_start_matches(['<', '~', '>']).parse::<f64>().ok().filter(|n| n.is_finite());
        } else if let Some(when) = part.strip_prefix("resets ") {
            resets_at = parse_reset(when, now);
        }
    }
    Some(TextLimit { kind, scope, used_percent: used?, resets_at })
}

/// `Jan 2, 10am (America/Regina)`, `Jan 9, 2027, 5:30am`, `3pm (UTC)`. Without a zone the server's local zone is used;
/// an unknown zone gives no time rather than a wrong one.
fn parse_reset(when: &str, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let (when, zone) = match when.split_once('(') {
        Some((when, zone)) => (when, Some(zone.split_once(')')?.0.trim())),
        None => (when, None),
    };
    match zone {
        Some(name) => resolve(when, now, &name.parse::<Tz>().ok()?),
        None => resolve(when, now, &Local),
    }
}

fn resolve<Z: TimeZone>(when: &str, now: DateTime<Utc>, zone: &Z) -> Option<DateTime<Utc>> {
    let cleaned = when.replace(',', " ");
    let mut words = cleaned.split_whitespace().filter(|w| *w != "at").peekable();
    let today = now.with_timezone(zone).date_naive();
    let at = |date: NaiveDate, time: NaiveTime| {
        zone.from_local_datetime(&NaiveDateTime::new(date, time)).earliest().map(|t| t.with_timezone(&Utc))
    };
    let month = words.peek().and_then(|w| month_number(w));
    let mut day = None;
    let mut year = None;
    if month.is_some() {
        words.next();
        day = Some(words.next()?.parse::<u32>().ok()?);
        year = words.peek().filter(|w| w.len() == 4).and_then(|w| w.parse::<i32>().ok());
        if year.is_some() {
            words.next();
        }
    }
    let time = parse_clock(&words.collect::<String>())?;
    match (month, day) {
        (Some(month), Some(day)) => {
            // Without a year, the candidate closest to now is meant: a reset is at most a few days away.
            let years = year.map_or_else(|| vec![today.year() - 1, today.year(), today.year() + 1], |y| vec![y]);
            years
                .into_iter()
                .filter_map(|y| at(NaiveDate::from_ymd_opt(y, month, day)?, time))
                .min_by_key(|t| (*t - now).num_seconds().abs())
        }
        _ => {
            let first = at(today, time)?;
            // A few minutes in the past is a reset that is just happening, not tomorrow's.
            if (now - first).num_minutes() > 5 { at(today.checked_add_days(Days::new(1))?, time) } else { Some(first) }
        }
    }
}

fn month_number(word: &str) -> Option<u32> {
    const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
    let head = word.get(..3)?.to_ascii_lowercase();
    MONTHS.iter().position(|m| *m == head).map(|i| i as u32 + 1)
}

/// `10am`, `10:30pm`, `17:00`.
fn parse_clock(s: &str) -> Option<NaiveTime> {
    let s = s.to_ascii_lowercase();
    let (digits, half) = match (s.strip_suffix("am"), s.strip_suffix("pm")) {
        (Some(d), _) => (d, Some(0)),
        (_, Some(d)) => (d, Some(12)),
        _ => (s.as_str(), None),
    };
    let (hour, minute) = match digits.split_once(':') {
        Some((h, m)) => (h.parse::<u32>().ok()?, m.parse::<u32>().ok()?),
        None if half.is_some() => (digits.parse::<u32>().ok()?, 0),
        None => return None,
    };
    let hour = match half {
        Some(add) if (1..=12).contains(&hour) => hour % 12 + add,
        Some(_) => return None,
        None => hour,
    };
    NaiveTime::from_hms_opt(hour, minute, 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The two lines of the reproduced bug, unchanged.
    const SAMPLE: &str = "You are currently using your subscription to power your Claude Code usage\n\n\
Current session: 29% used · 2h 46m of 5h · resets Jan 2, 10am (America/Regina)\n\
Current week (all models): 3% used · day 1 of 7 · resets Jan 9, 5am (America/Regina)\n\n\
Last 24h · 3328 requests · 32 sessions\n  86%  Review sessions active over many hours";

    fn utc(s: &str) -> DateTime<Utc> {
        s.parse().unwrap()
    }

    fn reset_of(line: &str, now: &str) -> Option<DateTime<Utc>> {
        parse(line, utc(now))[0].resets_at
    }

    #[test]
    fn the_reported_sample() {
        let found = parse(SAMPLE, utc("2027-01-02T13:47:00Z"));
        assert_eq!(
            found,
            [
                TextLimit { kind: "session", scope: None, used_percent: 29.0, resets_at: Some(utc("2027-01-02T16:00:00Z")) },
                TextLimit { kind: "weekly_all", scope: None, used_percent: 3.0, resets_at: Some(utc("2027-01-09T11:00:00Z")) },
            ]
        );
    }

    #[test]
    fn missing_pieces_are_tolerated() {
        let now = utc("2027-01-02T13:47:00Z");
        let found = parse("Current session: 5% used\nCurrent week (Opus only): <1% used · resets soon\nCurrent week (Fable): resets 5am", now);
        assert_eq!(found.len(), 2, "a line without a percentage is skipped");
        assert_eq!((found[0].used_percent, found[0].resets_at), (5.0, None));
        assert_eq!((found[1].kind, found[1].scope.as_deref(), found[1].used_percent), ("weekly_scoped", Some("Opus"), 1.0));
        assert_eq!(found[1].resets_at, None);
        assert!(parse("Estimated cost: $0.0000\nUsage: 0 input", now).is_empty());
    }

    #[test]
    fn zones_and_years() {
        let line = |when: &str| format!("Current session: 1% used · resets {when}");
        // Before and after the new year.
        assert_eq!(reset_of(&line("Jan 1, 2am (America/Regina)"), "2026-12-31T22:00:00Z"), Some(utc("2027-01-01T08:00:00Z")));
        assert_eq!(reset_of(&line("Dec 31, 11pm (UTC)"), "2027-01-01T00:02:00Z"), Some(utc("2026-12-31T23:00:00Z")));
        assert_eq!(reset_of(&line("Jan 9, 2027, 5:30pm (Asia/Seoul)"), "2027-01-02T00:00:00Z"), Some(utc("2027-01-09T08:30:00Z")));
        // Only a clock time: today, or tomorrow once it has passed.
        assert_eq!(reset_of(&line("10am (America/Regina)"), "2027-01-02T13:47:00Z"), Some(utc("2027-01-02T16:00:00Z")));
        assert_eq!(reset_of(&line("10am (America/Regina)"), "2027-01-02T20:00:00Z"), Some(utc("2027-01-03T16:00:00Z")));
        assert_eq!(reset_of(&line("10am (Mars/Olympus)"), "2027-01-02T13:47:00Z"), None);
    }
}
