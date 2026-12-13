//! Simplified recurrence form. Explicit inputs, no default grants or
//! provider/account access. Preview is read-only and never a save command.
use super::ContextMode;
use crate::scheduler::timeline::{CalendarDraft, GapChoice, OverlapChoice};
use crate::scheduler::{
    Missed,
    calendar::{Calendar, CalendarError, DstPolicy, Gap, Overlap, Rule},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Day {
    Mon,
    Tue,
    Wed,
    Thu,
    Fri,
    Sat,
    Sun,
}
impl Day {
    fn code(self) -> &'static str {
        match self {
            Self::Mon => "MO",
            Self::Tue => "TU",
            Self::Wed => "WE",
            Self::Thu => "TH",
            Self::Fri => "FR",
            Self::Sat => "SA",
            Self::Sun => "SU",
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Repeat {
    Once,
    Daily { every: u32 },
    Weekly { every: u32, days: Vec<Day> },
    Monthly { every: u32, day: u32 },
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum End {
    JobExpiry,
    Count(u32),
    UntilUtc(String),
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Form {
    pub start_local: String,
    pub zone: String,
    pub repeat: Repeat,
    pub end: End,
    pub gap: GapChoice,
    pub overlap: OverlapChoice,
    pub context: ContextMode,
    pub missed: Missed,
    pub from_ms: u64,
    pub through_ms: u64,
    pub expires_ms: u64,
    pub start_window_ms: u64,
    pub notify_local: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormError {
    Recurrence,
    Window,
    Missed,
    Calendar(CalendarError),
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewRow {
    pub local: String,
    pub due_ms: u64,
    pub offset_seconds: i32,
    pub overlap: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormPreview {
    pub rows: Vec<PreviewRow>,
    pub truncated: bool,
    pub gaps_skipped: u32,
    pub overlaps_resolved: u32,
    pub zone: String,
    pub tzdb_version: String,
    pub context: ContextMode,
    pub rrule: Option<String>,
    /// A preview does not indicate that a grant exists or a worker is online.
    pub requires_permission_review: bool,
}
#[derive(Debug, Clone)]
pub struct DraftReview {
    pub calendar: CalendarDraft,
    pub context: ContextMode,
    pub missed: Missed,
    pub expires_ms: u64,
    pub notify_local: bool,
}
impl Form {
    /// Retain the non-calendar user choices for review; still no save or approval.
    pub fn draft_review(&self) -> Result<DraftReview, FormError> {
        Ok(DraftReview {
            calendar: self.calendar_draft()?,
            context: self.context,
            missed: self.missed,
            expires_ms: self.expires_ms,
            notify_local: self.notify_local,
        })
    }
    fn rule_text(&self) -> Result<Option<String>, FormError> {
        let mut raw = match &self.repeat {
            Repeat::Once => {
                if self.end != End::JobExpiry {
                    return Err(FormError::Recurrence);
                }
                return Ok(None);
            }
            Repeat::Daily { every } if *every > 0 => format!("FREQ=DAILY;INTERVAL={every}"),
            Repeat::Weekly { every, days } if *every > 0 && !days.is_empty() && days.len() <= 7 => {
                let mut codes: Vec<_> = days.iter().map(|d| d.code()).collect();
                codes.sort_unstable();
                let count = codes.len();
                codes.dedup();
                if codes.len() != count {
                    return Err(FormError::Recurrence);
                }
                format!("FREQ=WEEKLY;INTERVAL={every};BYDAY={}", codes.join(","))
            }
            Repeat::Monthly { every, day } if *every > 0 && (1..=31).contains(day) => {
                format!("FREQ=MONTHLY;INTERVAL={every};BYMONTHDAY={day}")
            }
            _ => return Err(FormError::Recurrence),
        };
        match &self.end {
            End::JobExpiry => {}
            End::Count(n) if *n > 0 => raw.push_str(&format!(";COUNT={n}")),
            End::UntilUtc(s)
                if s.len() == 16
                    && s.bytes()
                        .all(|b| b.is_ascii_digit() || b == b'T' || b == b'Z') =>
            {
                raw.push_str(&format!(";UNTIL={s}"))
            }
            _ => return Err(FormError::Recurrence),
        }
        Ok(Some(raw))
    }
    pub fn preview(&self, limit: usize) -> Result<FormPreview, FormError> {
        if self.from_ms >= self.through_ms
            || self.through_ms > self.expires_ms
            || self.expires_ms == 0
        {
            return Err(FormError::Window);
        }
        if matches!(
            self.missed,
            Missed::RunOnce | Missed::RunOnceWithin { grace_ms: 0 }
        ) || (matches!(&self.repeat, Repeat::Once) && self.missed != Missed::Skip)
        {
            return Err(FormError::Missed);
        }
        let raw = self.rule_text()?;
        let rule = match &raw {
            Some(s) => Rule::parse(s).map_err(FormError::Calendar)?,
            None => Rule::once(),
        };
        let dst = DstPolicy {
            gap: match self.gap {
                GapChoice::Skip => Gap::Skip,
                GapChoice::Reject => Gap::Reject,
            },
            overlap: match self.overlap {
                OverlapChoice::First => Overlap::First,
                OverlapChoice::Last => Overlap::Last,
                OverlapChoice::Reject => Overlap::Reject,
            },
        };
        let calendar =
            Calendar::new(&self.start_local, &self.zone, rule, dst).map_err(FormError::Calendar)?;
        let p = calendar
            .preview(self.from_ms, self.through_ms, limit)
            .map_err(FormError::Calendar)?;
        Ok(FormPreview {
            rows: p
                .instants
                .into_iter()
                .map(|i| PreviewRow {
                    local: i.local.format("%Y-%m-%dT%H:%M:%S").to_string(),
                    due_ms: i.due_ms,
                    offset_seconds: i.offset_seconds,
                    overlap: i.overlap,
                })
                .collect(),
            truncated: p.truncated,
            gaps_skipped: p.gaps_skipped,
            overlaps_resolved: p.overlaps_resolved,
            zone: calendar.zone().into(),
            tzdb_version: p.tzdb_version.into(),
            context: self.context,
            rrule: raw,
            requires_permission_review: true,
        })
    }
    /// Produces a validated calendar draft only when complete and nonempty.
    /// Caller still supplies prompt/policy/revision/context/target and exact
    /// authorization; no implicit approval or saved job.
    pub fn calendar_draft(&self) -> Result<CalendarDraft, FormError> {
        let p = self.preview(crate::scheduler::calendar::MAX_PREVIEW)?;
        if p.truncated {
            return Err(FormError::Calendar(CalendarError::Truncated));
        }
        if p.rows.is_empty() {
            return Err(FormError::Calendar(CalendarError::Empty));
        }
        for r in &p.rows {
            r.due_ms
                .checked_add(self.start_window_ms)
                .ok_or(FormError::Window)?;
            if let Missed::RunOnceWithin { grace_ms } = self.missed {
                r.due_ms.checked_add(grace_ms).ok_or(FormError::Window)?;
            }
        }
        Ok(CalendarDraft {
            start_local: self.start_local.clone(),
            zone: p.zone,
            rule: p.rrule,
            gap: self.gap,
            overlap: self.overlap,
            from_ms: self.from_ms,
            until_ms: self.through_ms,
            start_window_ms: self.start_window_ms,
        })
    }
}
