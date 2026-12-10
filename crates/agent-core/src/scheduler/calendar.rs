//! Optional F16 calendar lab. Bounded RFC5545 subset; no host clock, I/O,
//! timers or execution. Time zone data comes from the pinned chrono-tz crate.
use super::{Job, Missed, Occurrence};
use chrono::{
    DateTime, Datelike, LocalResult, NaiveDate, NaiveDateTime, Offset, TimeZone, Timelike, Utc,
    Weekday,
};
use chrono_tz::Tz;

pub const MAX_PREVIEW: usize = 128;
pub const MAX_SCAN_DAYS: u64 = 36_600;
pub const MAX_RULE_BYTES: usize = 512;
/// Package version, NOT a claim about the embedded IANA release identifier.
pub const TZ_PROVIDER: &str = "chrono-tz 0.10.4";
/// Embedded release, not a statement that these are the latest IANA rules.
pub const TZDB_VERSION: &str = chrono_tz::IANA_TZDB_VERSION;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CalendarError {
    Rule,
    Unsupported,
    Duplicate,
    Date,
    Zone,
    Range,
    AnchorMismatch,
    Ambiguous,
    Nonexistent,
    Limit,
    Empty,
    Truncated,
    JobMismatch,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Frequency {
    Once,
    Daily,
    Weekly,
    Monthly,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Overlap {
    First,
    Last,
    Reject,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gap {
    Skip,
    Reject,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DstPolicy {
    pub gap: Gap,
    pub overlap: Overlap,
}
impl Default for DstPolicy {
    fn default() -> Self {
        Self {
            gap: Gap::Skip,
            overlap: Overlap::First,
        }
    }
}
/// Rule fields remain private to preserve validation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    frequency: Frequency,
    interval: u32,
    count: Option<u32>,
    until_ms: Option<u64>,
    weekdays: u8,
    monthday: Option<u32>,
}
fn positive(s: &str) -> Result<u32, CalendarError> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(CalendarError::Rule);
    }
    s.parse::<u32>()
        .ok()
        .filter(|n| *n > 0)
        .ok_or(CalendarError::Rule)
}
fn local_time(s: &str) -> Result<NaiveDateTime, CalendarError> {
    let dt =
        NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M:%S").map_err(|_| CalendarError::Date)?;
    if s.len() != 19
        || dt.format("%Y-%m-%dT%H:%M:%S").to_string() != s
        || dt.nanosecond() != 0
        || !(1970..=9999).contains(&dt.year())
    {
        return Err(CalendarError::Date);
    }
    Ok(dt)
}
fn utc_until(s: &str) -> Result<u64, CalendarError> {
    let dt = NaiveDateTime::parse_from_str(s, "%Y%m%dT%H%M%SZ").map_err(|_| CalendarError::Date)?;
    if s.len() != 16
        || dt.format("%Y%m%dT%H%M%SZ").to_string() != s
        || dt.nanosecond() != 0
        || !(1970..=9999).contains(&dt.year())
    {
        return Err(CalendarError::Date);
    }
    u64::try_from(dt.and_utc().timestamp_millis()).map_err(|_| CalendarError::Range)
}
fn weekday_bit(d: Weekday) -> u8 {
    1 << d.num_days_from_monday()
}
fn weekdays(s: &str) -> Result<u8, CalendarError> {
    let mut bits = 0;
    for day in s.split(',') {
        let d = match day {
            "MO" => Weekday::Mon,
            "TU" => Weekday::Tue,
            "WE" => Weekday::Wed,
            "TH" => Weekday::Thu,
            "FR" => Weekday::Fri,
            "SA" => Weekday::Sat,
            "SU" => Weekday::Sun,
            _ => return Err(CalendarError::Unsupported),
        };
        let bit = weekday_bit(d);
        if bits & bit != 0 {
            return Err(CalendarError::Duplicate);
        }
        bits |= bit;
    }
    Ok(bits)
}
impl Rule {
    pub const fn once() -> Self {
        Self {
            frequency: Frequency::Once,
            interval: 1,
            count: Some(1),
            until_ms: None,
            weekdays: 0,
            monthday: None,
        }
    }
    pub const fn frequency(&self) -> Frequency {
        self.frequency
    }
    /// Strict uppercase subset: FREQ, INTERVAL, COUNT or UTC UNTIL,
    /// BYDAY (weekly only), BYMONTHDAY (monthly one positive day).
    /// WKST is fixed to Monday. No ordinal BYDAY or other BY* expansion.
    pub fn parse(raw: &str) -> Result<Self, CalendarError> {
        if raw.is_empty() || raw.len() > MAX_RULE_BYTES {
            return Err(CalendarError::Rule);
        }
        let raw = raw.strip_prefix("RRULE:").unwrap_or(raw);
        let mut freq = None;
        let mut interval = None;
        let mut count = None;
        let mut until = None;
        let mut days = None;
        let mut monthday = None;
        for pair in raw.split(';') {
            let (k, v) = pair.split_once('=').ok_or(CalendarError::Rule)?;
            match k {
                "FREQ" if freq.is_none() => {
                    freq = Some(match v {
                        "DAILY" => Frequency::Daily,
                        "WEEKLY" => Frequency::Weekly,
                        "MONTHLY" => Frequency::Monthly,
                        _ => return Err(CalendarError::Unsupported),
                    })
                }
                "INTERVAL" if interval.is_none() => interval = Some(positive(v)?),
                "COUNT" if count.is_none() => count = Some(positive(v)?),
                "UNTIL" if until.is_none() => until = Some(utc_until(v)?),
                "BYDAY" if days.is_none() => days = Some(weekdays(v)?),
                "BYMONTHDAY" if monthday.is_none() => monthday = Some(positive(v)?),
                "FREQ" | "INTERVAL" | "COUNT" | "UNTIL" | "BYDAY" | "BYMONTHDAY" => {
                    return Err(CalendarError::Duplicate);
                }
                _ => return Err(CalendarError::Unsupported),
            }
        }
        let frequency = freq.ok_or(CalendarError::Rule)?;
        if count.is_some() && until.is_some() {
            return Err(CalendarError::Rule);
        }
        if days.is_some() && frequency != Frequency::Weekly
            || monthday.is_some() && frequency != Frequency::Monthly
        {
            return Err(CalendarError::Unsupported);
        }
        if monthday.is_some_and(|d| d > 31) {
            return Err(CalendarError::Rule);
        }
        let interval = interval.unwrap_or(1);
        // Defensive finite scan bound, not a production recurrence limit.
        if interval > MAX_SCAN_DAYS as u32 {
            return Err(CalendarError::Limit);
        }
        Ok(Self {
            frequency,
            interval,
            count,
            until_ms: until,
            weekdays: days.unwrap_or(0),
            monthday,
        })
    }
    fn matches(&self, anchor: NaiveDate, date: NaiveDate) -> bool {
        let delta = date.signed_duration_since(anchor).num_days();
        if delta < 0 {
            return false;
        }
        let interval = i64::from(self.interval);
        match self.frequency {
            Frequency::Once => delta == 0,
            Frequency::Daily => delta % interval == 0,
            Frequency::Weekly => {
                let week = (delta + i64::from(anchor.weekday().num_days_from_monday())) / 7;
                let days = if self.weekdays == 0 {
                    weekday_bit(anchor.weekday())
                } else {
                    self.weekdays
                };
                week % interval == 0 && days & weekday_bit(date.weekday()) != 0
            }
            Frequency::Monthly => {
                let months = i64::from(date.year() - anchor.year()) * 12 + i64::from(date.month())
                    - i64::from(anchor.month());
                months % interval == 0 && date.day() == self.monthday.unwrap_or(anchor.day())
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalendarInstant {
    pub local: NaiveDateTime,
    pub due_ms: u64,
    pub offset_seconds: i32,
    pub overlap: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preview {
    pub instants: Vec<CalendarInstant>,
    /// More matching occurrences within the requested UTC window.
    pub truncated: bool,
    /// Diagnostic counts for matching dates visited from DTSTART (including
    /// earlier than the preview window), not the full lifetime of the rule.
    pub gaps_skipped: u32,
    pub overlaps_resolved: u32,
    pub tz_provider: &'static str,
    pub tzdb_version: &'static str,
}
enum Resolution {
    Gap,
    Outside,
    Instant(CalendarInstant),
}
#[derive(Debug, Clone)]
pub struct Calendar {
    start: NaiveDateTime,
    tz: Tz,
    rule: Rule,
    dst: DstPolicy,
}
impl Calendar {
    pub fn new(
        start_local: &str,
        zone: &str,
        rule: Rule,
        dst: DstPolicy,
    ) -> Result<Self, CalendarError> {
        let start = local_time(start_local)?;
        if zone.len() > 128 {
            return Err(CalendarError::Zone);
        }
        let tz = zone.parse::<Tz>().map_err(|_| CalendarError::Zone)?;
        if !rule.matches(start.date(), start.date()) {
            return Err(CalendarError::AnchorMismatch);
        }
        Ok(Self {
            start,
            tz,
            rule,
            dst,
        })
    }
    pub fn zone(&self) -> &'static str {
        self.tz.name()
    }
    fn resolve(
        &self,
        local: NaiveDateTime,
        end_local: NaiveDateTime,
        to_ms: u64,
    ) -> Result<Resolution, CalendarError> {
        let (dt, overlap) = match self.tz.from_local_datetime(&local) {
            LocalResult::Single(dt) => (dt, false),
            LocalResult::None => {
                if local >= end_local {
                    return Ok(Resolution::Outside);
                }
                return match self.dst.gap {
                    Gap::Skip => Ok(Resolution::Gap),
                    Gap::Reject => Err(CalendarError::Nonexistent),
                };
            }
            LocalResult::Ambiguous(a, b) => {
                let (first, last) = if a <= b { (a, b) } else { (b, a) };
                // At a fall-back boundary a wall time later than end_local can
                // still occur before the UTC end in the earlier fold.
                let first_ms =
                    u64::try_from(first.timestamp_millis()).map_err(|_| CalendarError::Range)?;
                if first_ms >= to_ms {
                    return Ok(Resolution::Outside);
                }
                match self.dst.overlap {
                    Overlap::First => (first, true),
                    Overlap::Last => (last, true),
                    Overlap::Reject => return Err(CalendarError::Ambiguous),
                }
            }
        };
        let due_ms = u64::try_from(dt.timestamp_millis()).map_err(|_| CalendarError::Range)?;
        if due_ms >= to_ms {
            return Ok(Resolution::Outside);
        }
        Ok(Resolution::Instant(CalendarInstant {
            local,
            due_ms,
            offset_seconds: dt.offset().fix().local_minus_utc(),
            overlap,
        }))
    }

    /// UTC window [from_ms,to_ms), COUNT is global from DTSTART (not reset
    /// per page), UNTIL is inclusive. Invalid month days and DST gaps are
    /// skipped without consuming COUNT. Bounded scan fails rather than silently
    /// truncating the horizon. Only the output limit sets truncated=true.
    pub fn preview(
        &self,
        from_ms: u64,
        to_ms: u64,
        limit: usize,
    ) -> Result<Preview, CalendarError> {
        if from_ms >= to_ms {
            return Err(CalendarError::Range);
        }
        if !(1..=MAX_PREVIEW).contains(&limit) {
            return Err(CalendarError::Limit);
        }
        let requested_end = DateTime::<Utc>::from_timestamp_millis(
            i64::try_from(to_ms).map_err(|_| CalendarError::Range)?,
        )
        .ok_or(CalendarError::Range)?;
        if !(1970..=9999).contains(&requested_end.year()) {
            return Err(CalendarError::Range);
        }
        let effective_end = self
            .rule
            .until_ms
            .map_or(to_ms, |u| to_ms.min(u.saturating_add(1)));
        let mut out = Preview {
            instants: Vec::new(),
            truncated: false,
            gaps_skipped: 0,
            overlaps_resolved: 0,
            tz_provider: TZ_PROVIDER,
            tzdb_version: TZDB_VERSION,
        };
        if from_ms >= effective_end {
            return Ok(out);
        }
        let end_utc = DateTime::<Utc>::from_timestamp_millis(
            i64::try_from(effective_end).map_err(|_| CalendarError::Range)?,
        )
        .ok_or(CalendarError::Range)?;
        // One local-day margin prevents assuming UTC and local date align.
        let end_local = end_utc.with_timezone(&self.tz).naive_local();
        let end = end_local.date().succ_opt().ok_or(CalendarError::Range)?;
        let mut date = self.start.date();
        let mut seen = 0_u32;
        let mut scans = 0_u64;
        let mut previous = None;
        while date <= end {
            scans += 1;
            if scans > MAX_SCAN_DAYS {
                return Err(CalendarError::Limit);
            }
            if self.rule.matches(self.start.date(), date) {
                let local = date.and_time(self.start.time());
                match self.resolve(local, end_local, effective_end)? {
                    Resolution::Outside => break,
                    Resolution::Gap => {
                        out.gaps_skipped += 1;
                    }
                    Resolution::Instant(instant) => {
                        if self.rule.count.is_some_and(|count| seen >= count) {
                            break;
                        }
                        if previous.is_some_and(|p| instant.due_ms <= p) {
                            return Err(CalendarError::Range);
                        }
                        previous = Some(instant.due_ms);
                        seen = seen.checked_add(1).ok_or(CalendarError::Limit)?;
                        if instant.overlap {
                            out.overlaps_resolved += 1;
                        }
                        if instant.due_ms >= from_ms {
                            if out.instants.len() == limit {
                                out.truncated = true;
                                break;
                            }
                            out.instants.push(instant);
                        }
                        if self.rule.count.is_some_and(|count| seen >= count) {
                            break;
                        }
                    }
                }
            }
            if self.rule.frequency == Frequency::Once {
                break;
            }
            date = date.succ_opt().ok_or(CalendarError::Range)?;
        }
        Ok(out)
    }

    /// Produce the exact finite horizon for the existing scheduler. An incomplete
    /// or empty preview is an error; no implicit renewal, execution or grant.
    /// Latest start is inclusive and strictly before job expiry.
    pub fn materialize(
        &self,
        from_ms: u64,
        to_ms: u64,
        start_window_ms: u64,
        expires_ms: u64,
    ) -> Result<Vec<Occurrence>, CalendarError> {
        if to_ms > expires_ms || expires_ms == 0 {
            return Err(CalendarError::Range);
        }
        let preview = self.preview(from_ms, to_ms, MAX_PREVIEW)?;
        if preview.truncated {
            return Err(CalendarError::Truncated);
        }
        if preview.instants.is_empty() {
            return Err(CalendarError::Empty);
        }
        preview
            .instants
            .into_iter()
            .map(|i| {
                let latest = i
                    .due_ms
                    .checked_add(start_window_ms)
                    .ok_or(CalendarError::Range)?
                    .min(expires_ms - 1);
                Ok(Occurrence {
                    due_ms: i.due_ms,
                    latest_start_ms: latest,
                })
            })
            .collect()
    }
    /// Apply to a draft Job only. Registration still checks scope/configuration,
    /// and existing persisted revisions remain immutable.
    pub fn fill_job(
        &self,
        job: &mut Job,
        from_ms: u64,
        to_ms: u64,
        start_window_ms: u64,
        missed: Missed,
    ) -> Result<(), CalendarError> {
        if matches!(
            missed,
            Missed::RunOnce | Missed::RunOnceWithin { grace_ms: 0 }
        ) || (self.rule.frequency == Frequency::Once && !matches!(missed, Missed::Skip))
        {
            return Err(CalendarError::JobMismatch);
        }
        let occurrences = self.materialize(from_ms, to_ms, start_window_ms, job.expires_ms)?;
        if let Missed::RunOnceWithin { grace_ms } = missed {
            if occurrences
                .iter()
                .any(|o| o.due_ms.checked_add(grace_ms).is_none())
            {
                return Err(CalendarError::Range);
            }
        }
        job.timezone = self.zone().into();
        job.recurring = self.rule.frequency != Frequency::Once;
        job.occurrences = occurrences;
        job.missed = missed;
        Ok(())
    }
}
