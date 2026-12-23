//! Clock-time triggers: an entry's `at` times of day, optionally limited to `days`, evaluated in
//! the computer's local time zone (so daylight-saving changes move with the wall clock).
//!
//! Saved definitions hold canonical values (`HH:MM`, `mon`..`sun`); `parse_times` and
//! `parse_days` accept the friendlier spellings people type and normalize them.
use anyhow::{Context, Result, bail, ensure};
use jiff::{
    Timestamp,
    civil::{Date, Weekday},
    tz::TimeZone,
};

const MAX_TIMES: usize = 8;
/// A time missed while the computer slept or no scheduler ran still runs once if a scheduler sees
/// it within this window; older ones are skipped, never replayed as a backlog.
pub const CATCH_UP_SECS: u64 = 6 * 3600;

const DAYS: [(&str, Weekday); 7] = [
    ("mon", Weekday::Monday),
    ("tue", Weekday::Tuesday),
    ("wed", Weekday::Wednesday),
    ("thu", Weekday::Thursday),
    ("fri", Weekday::Friday),
    ("sat", Weekday::Saturday),
    ("sun", Weekday::Sunday),
];

/// `8`, `8:30`, `08:00`, `8am`, `8:30 pm`, `noon`, `midnight`; values may be comma-separated.
/// Returns sorted, deduplicated `HH:MM` strings.
pub fn parse_times(values: &[String]) -> Result<Vec<String>> {
    let mut times = Vec::new();
    for text in values.iter().flat_map(|value| value.split(',')) {
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        let (hour, minute) = parse_time(text)?;
        times.push(format!("{hour:02}:{minute:02}"));
    }
    times.sort();
    times.dedup();
    ensure!(times.len() <= MAX_TIMES, "at most {MAX_TIMES} times of day");
    Ok(times)
}

fn parse_time(text: &str) -> Result<(u8, u8)> {
    let lower = text.to_ascii_lowercase().replace([' ', '.'], "");
    match lower.as_str() {
        "noon" => return Ok((12, 0)),
        "midnight" => return Ok((0, 0)),
        _ => {}
    }
    let (clock, meridiem) = if let Some(clock) = lower.strip_suffix("am") {
        (clock, Some(false))
    } else if let Some(clock) = lower.strip_suffix("pm") {
        (clock, Some(true))
    } else {
        (lower.as_str(), None)
    };
    let invalid = || format!("invalid time {text:?}; use 24-hour HH:MM such as 08:00, or 8am");
    let (hour, minute) = clock.split_once(':').unwrap_or((clock, "0"));
    let all_digits = |part: &str| {
        !part.is_empty() && part.len() <= 2 && part.bytes().all(|b| b.is_ascii_digit())
    };
    ensure!(all_digits(hour) && all_digits(minute), invalid());
    let (mut hour, minute): (u8, u8) = (hour.parse()?, minute.parse()?);
    ensure!(minute < 60, invalid());
    match meridiem {
        Some(pm) => {
            ensure!((1..=12).contains(&hour), invalid());
            hour = hour % 12 + if pm { 12 } else { 0 };
        }
        None => ensure!(hour < 24, invalid()),
    }
    Ok((hour, minute))
}

/// `weekdays`, `weekends`, `daily`, `mon-fri`, `monday`, `tue,thu`; values may be comma- or
/// space-separated. Returns canonical day names in week order; empty (or `daily`) is every day.
pub fn parse_days(values: &[String]) -> Result<Vec<String>> {
    let mut chosen = [false; 7];
    let words = values
        .iter()
        .flat_map(|value| value.split([',', ' ']))
        .map(str::trim)
        .filter(|word| !word.is_empty());
    for word in words {
        let word = word.to_ascii_lowercase();
        match word.as_str() {
            "daily" | "everyday" | "all" => chosen = [true; 7],
            "weekdays" | "weekday" => chosen[..5].fill(true),
            "weekends" | "weekend" => chosen[5..].fill(true),
            _ => {
                let (from, to) = word.split_once('-').unwrap_or((&word, &word));
                let (from, to) = (day_index(from)?, day_index(to)?);
                ensure!(
                    from <= to,
                    "day range {word:?} must run Monday to Sunday order"
                );
                chosen[from..=to].fill(true);
            }
        }
    }
    if chosen.iter().all(|day| *day) {
        return Ok(Vec::new());
    }
    Ok(DAYS
        .iter()
        .zip(chosen)
        .filter(|(_, on)| *on)
        .map(|((name, _), _)| (*name).to_owned())
        .collect())
}

fn day_index(word: &str) -> Result<usize> {
    let short = word.get(..3).unwrap_or(word);
    let index = DAYS
        .iter()
        .position(|(name, _)| *name == short)
        .with_context(|| {
            format!("invalid day {word:?}; use mon..sun, weekdays, weekends or daily")
        })?;
    let full = [
        "monday",
        "tuesday",
        "wednesday",
        "thursday",
        "friday",
        "saturday",
        "sunday",
    ];
    ensure!(
        word.len() == 3 || full[index].starts_with(word),
        "invalid day {word:?}; use mon..sun, weekdays, weekends or daily"
    );
    Ok(index)
}

/// Saved definitions hold only canonical values.
pub(super) fn validate(at: &[String], days: &[String]) -> Result<()> {
    if at.is_empty() {
        ensure!(days.is_empty(), "days need at least one --at time");
        return Ok(());
    }
    ensure!(at.len() <= MAX_TIMES, "at most {MAX_TIMES} times of day");
    for time in at {
        if canonical_time(time).is_none() {
            bail!("invalid saved time {time:?}; expected HH:MM");
        }
    }
    ensure!(
        parse_days(days)? == days,
        "invalid saved days; expected distinct mon..sun in week order"
    );
    Ok(())
}

fn canonical_time(text: &str) -> Option<(i8, i8)> {
    let (hour, minute) = text.split_once(':')?;
    if hour.len() != 2 || minute.len() != 2 {
        return None;
    }
    let (hour, minute): (i8, i8) = (hour.parse().ok()?, minute.parse().ok()?);
    ((0..24).contains(&hour) && (0..60).contains(&minute)).then_some((hour, minute))
}

/// Every slot on `date`, as Unix seconds. A time skipped by a daylight-saving jump runs at the
/// shifted wall time; a repeated one runs once, at its first occurrence.
fn slots_on<'a>(
    date: Date,
    at: &'a [String],
    days: &'a [String],
    tz: &'a TimeZone,
) -> impl Iterator<Item = u64> + 'a {
    let open = days.is_empty()
        || DAYS
            .iter()
            .any(|(name, day)| *day == date.weekday() && days.iter().any(|d| d == name));
    at.iter()
        .filter(move |_| open)
        .filter_map(|time| canonical_time(time))
        .filter_map(move |(hour, minute)| {
            date.at(hour, minute, 0, 0)
                .to_zoned_datetime(tz.clone())
                .ok()
        })
        .filter_map(|zoned| u64::try_from(zoned.timestamp().as_second()).ok())
}

fn local_date(secs: u64, tz: &TimeZone) -> Option<Date> {
    let stamp = Timestamp::from_second(i64::try_from(secs).ok()?).ok()?;
    Some(stamp.to_zoned_datetime(tz.clone()).date())
}

/// The latest slot in `(since, now]` that is at most `CATCH_UP_SECS` old: the time a run is due
/// for. Only today and yesterday can hold one, since the window is shorter than a day.
pub(super) fn due_slot(
    at: &[String],
    days: &[String],
    since: u64,
    now: u64,
    tz: &TimeZone,
) -> Option<u64> {
    if at.is_empty() {
        return None;
    }
    let today = local_date(now, tz)?;
    [today.yesterday().ok(), Some(today)]
        .into_iter()
        .flatten()
        .flat_map(|date| slots_on(date, at, days, tz).collect::<Vec<_>>())
        .filter(|slot| *slot > since && *slot <= now && now - slot <= CATCH_UP_SECS)
        .max()
}

/// The first slot strictly after `after`, looking at most eight days ahead.
pub(super) fn next_slot(at: &[String], days: &[String], after: u64, tz: &TimeZone) -> Option<u64> {
    let mut date = local_date(after, tz)?;
    for _ in 0..=8 {
        if let Some(slot) = slots_on(date, at, days, tz)
            .filter(|slot| *slot > after)
            .min()
        {
            return Some(slot);
        }
        date = date.tomorrow().ok()?;
    }
    None
}

/// `at 08:00 on weekdays`, `at 08:00, 18:00`.
pub(super) fn describe(at: &[String], days: &[String]) -> String {
    let when = match days
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        [] => String::new(),
        ["mon", "tue", "wed", "thu", "fri"] => " on weekdays".into(),
        ["sat", "sun"] => " on weekends".into(),
        named => format!(" on {}", named.join(",")),
    };
    format!("at {}{when}", at.join(", "))
}

#[cfg(test)]
mod tests;
