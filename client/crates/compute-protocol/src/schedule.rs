use crate::clock::UtcInstant;
use anyhow::{Context, Result, ensure};
use jiff::{
    Timestamp,
    tz::{AmbiguousOffset, TimeZone, TimeZoneDatabase},
};
use jiff_cron::{Schedule, jiff as cron_clock};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{str::FromStr, sync::LazyLock};

const MAX_PREVIEW: usize = 100;
const SECONDS_PER_MINUTE: i64 = 60;
// Cover civil gaps (including a skipped day) without an unbounded scan.
const GAP_SEARCH_MINUTES: usize = 3000;

static SCHEDULE_ZONES: LazyLock<TimeZoneDatabase> = LazyLock::new(TimeZoneDatabase::bundled);

#[derive(Default, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScheduleSearch {
    /// Match the schedule name, ID, workload name, or workload identifier.
    pub q: Option<String>,
    pub status: Option<ScheduleStatus>,
    /// Read next_after from the previous result with the same filters.
    pub after: Option<uuid::Uuid>,
}

#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UpcomingSchedulesQuery {
    pub q: Option<String>,
    /// Maximum results in this page, from 1 to 25. Defaults to 25.
    pub limit: Option<u8>,
    pub after_time: Option<UtcInstant>,
    pub after_id: Option<uuid::Uuid>,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct UpcomingSchedule {
    pub id: uuid::Uuid,
    pub label: Option<String>,
    pub template: String,
    pub kind: String,
    pub timezone: Option<String>,
    pub next_at: UtcInstant,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct ScheduleTimeCursor {
    pub time: UtcInstant,
    pub id: uuid::Uuid,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct UpcomingSchedulePage {
    pub schedules: Vec<UpcomingSchedule>,
    pub next_after: Option<ScheduleTimeCursor>,
    pub due_count: i64,
    pub checked_at: UtcInstant,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleStatus {
    Scheduled,
    Paused,
    Finished,
}

impl ScheduleStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Scheduled => "scheduled",
            Self::Paused => "paused",
            Self::Finished => "finished",
        }
    }
}

pub(crate) fn bundled_zone(name: &str) -> Result<TimeZone> {
    Ok(SCHEDULE_ZONES.get(name)?)
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Timing {
    Immediate,
    Once {
        at: UtcInstant,
    },
    Cron {
        expression: String,
        timezone: String,
    },
}
impl Timing {
    /// The offset from the same bundled time-zone data used by the scheduler.
    pub fn utc_offset_seconds_at(&self, at: UtcInstant) -> Result<Option<i32>> {
        match self {
            Self::Cron { timezone, .. } => {
                let instant = Timestamp::from_second(at.timestamp())?;
                Ok(Some(bundled_zone(timezone)?.to_offset(instant).seconds()))
            }
            _ => Ok(None),
        }
    }

    pub fn validate(&self) -> Result<()> {
        if let Self::Cron {
            expression,
            timezone,
        } = self
        {
            cron_schedule(expression, timezone)?;
        }
        Ok(())
    }
}
/// A minute on a named time zone's clock. Resolve to explicit timestamps
/// before sending or storing a one-time schedule.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LocalStart {
    pub date: String,
    pub time: String,
    pub timezone: String,
}

impl LocalStart {
    pub fn candidates(&self) -> Result<Vec<String>> {
        ensure!(
            self.date.len() == 10
                && self.time.len() == 5
                && (1..=80).contains(&self.timezone.len()),
            "invalid local schedule time"
        );
        let wall: jiff::civil::DateTime = format!("{}T{}:00", self.date, self.time).parse()?;
        let zone = bundled_zone(&self.timezone)?;
        let choice = zone.to_ambiguous_timestamp(wall);
        let instants = match choice.offset() {
            AmbiguousOffset::Gap { .. } => return Ok(vec![]),
            AmbiguousOffset::Fold { .. } => vec![choice.earlier()?, choice.later()?],
            AmbiguousOffset::Unambiguous { .. } => vec![choice.earlier()?],
        };
        instants
            .into_iter()
            .map(|instant| {
                let at = UtcInstant::from_timestamp(instant.as_second(), 0)
                    .context("schedule instant is outside the supported time range")?;
                let offset = zone.to_offset(instant).seconds();
                ensure!(
                    i64::from(offset) % SECONDS_PER_MINUTE == 0,
                    "schedule time requires a minute-aligned offset"
                );
                Ok(at.at_offset(offset)?.to_string())
            })
            .collect()
    }
}

fn cron_schedule(expression: &str, timezone: &str) -> Result<(TimeZone, Schedule)> {
    ensure!(
        expression.len() <= 128 && expression.split_whitespace().count() == 5,
        "timing.expression must contain five cron fields with at most 128 characters"
    );
    let tz = bundled_zone(timezone).context("timing.timezone must be a valid IANA time zone")?;
    let cron = Schedule::from_str(&format!("0 {expression}"))
        .context("timing.expression contains an invalid cron field")?;
    Ok((tz, cron))
}

/// Iterate the cron expression on a synthetic UTC wall clock. Map each civil
/// match explicitly so a library's DST fold/gap default never decides billing.
pub fn upcoming(t: &Timing, after: UtcInstant, count: usize) -> Result<Vec<UtcInstant>> {
    ensure!(count <= MAX_PREVIEW, "preview limit");
    if count == 0 {
        return Ok(vec![]);
    }
    match t {
        Timing::Immediate => Ok(vec![after]),
        Timing::Once { at } => Ok(if *at > after { vec![*at] } else { vec![] }),
        Timing::Cron {
            expression,
            timezone,
        } => {
            let (tz, cron) = cron_schedule(expression, timezone)?;
            let offset = tz.to_offset(Timestamp::from_second(after.timestamp())?);
            // The cron parser uses its own Jiff version. Exchange whole
            // seconds only and resolve real time zones with our pinned database.
            let reference = after.timestamp() + i64::from(offset.seconds()) - SECONDS_PER_MINUTE;
            let local = cron_clock::Timestamp::from_second(reference)?
                .to_zoned(cron_clock::tz::TimeZone::UTC);
            let mut result = Vec::with_capacity(count);
            for instant in cron.after(local).take(count * 4 + GAP_SEARCH_MINUTES) {
                let wall_time = TimeZone::UTC
                    .to_datetime(Timestamp::from_second(instant.timestamp().as_second())?);
                let local = tz.to_ambiguous_timestamp(wall_time);
                if matches!(local.offset(), AmbiguousOffset::Gap { .. }) {
                    continue;
                }
                let resolved = local.earlier()?;
                let real = UtcInstant::from_timestamp(resolved.as_second(), 0)
                    .context("schedule occurrence is outside the supported time range")?;
                if real > after {
                    result.push(real);
                }
                if result.len() == count {
                    break;
                }
            }
            Ok(result)
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct ScheduleOptions {
    pub max_active_runs: u16,
    pub catch_up_count: u8,
    pub catch_up_age_s: u32,
}
impl Default for ScheduleOptions {
    fn default() -> Self {
        Self {
            max_active_runs: 1,
            catch_up_count: 0,
            catch_up_age_s: 0,
        }
    }
}
impl ScheduleOptions {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            (1..=32).contains(&self.max_active_runs),
            "options.max_active_runs must be between 1 and 32"
        );
        ensure!(
            self.catch_up_count <= 32,
            "options.catch_up_count must be between 0 and 32"
        );
        ensure!(
            self.catch_up_age_s <= 86400,
            "options.catch_up_age_s must be between 0 and 86,400 seconds"
        );
        ensure!(
            (self.catch_up_count == 0) == (self.catch_up_age_s == 0),
            "options.catch_up_count and options.catch_up_age_s must both be set or both be zero"
        );
        Ok(())
    }
}
#[derive(Clone, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScheduleDefinition {
    pub job: crate::domain::JobDef,
    pub timing: Timing,
    #[serde(default)]
    pub options: ScheduleOptions,
}
