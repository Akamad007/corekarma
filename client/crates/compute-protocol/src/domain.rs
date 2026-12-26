use crate::clock::{CalendarDate, LocalInstant, UtcInstant, WallTime};
use anyhow::{Context, Result, bail, ensure};
use jiff::{
    Timestamp,
    tz::{AmbiguousOffset, TimeZone},
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use time::{Duration, PrimitiveDateTime};
use uuid::Uuid;

pub const MAX_BLOB: usize = 8 * 1024 * 1024;
/// Maximum simultaneous CPU worker slots on one qualified host.
pub const MAX_PROVIDER_WORKERS: u16 = 64;
/// A host may run independent tasks on different physical devices.
pub const MAX_PROVIDER_GPUS: u8 = 32;
pub fn digest(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}
pub fn hash_ok(h: &str) -> bool {
    h.len() == 64
        && h.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
/// Native age X25519 recipients use lowercase Bech32 and a 32-byte public key.
pub fn result_recipient_ok(address: &str) -> bool {
    use bech32::FromBase32;
    if address.len() != 62 || !address.starts_with("age1") {
        return false;
    }
    let Ok((prefix, data, bech32::Variant::Bech32)) = bech32::decode(address) else {
        return false;
    };
    let Ok(bytes) = Vec::<u8>::from_base32(&data) else {
        return false;
    };
    let Ok(public_key) = <[u8; 32]>::try_from(bytes) else {
        return false;
    };
    // RFC 7748 section 6.1. A fixed public scalar suffices for the all-zero
    // check. This value is never used as an encryption key.
    prefix == "age" && x25519_dalek::x25519([42; 32], public_key) != [0; 32]
}

pub fn name_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-._".contains(&b))
}

macro_rules! record {
    ($name:ident { $($(#[$attr:meta])* $field:ident : $ty:ty),* $(,)? }) => {
        #[derive(Debug,Clone,Serialize,Deserialize,JsonSchema,PartialEq,Eq)]
        #[serde(deny_unknown_fields)]
        pub struct $name { $( $(#[$attr])* pub $field:$ty),* }
    }
}
record!(Resources {
    cpu_millis: u32,
    ram_mib: u32,
    scratch_mib: u32,
    gpus: u8
});
impl Resources {
    pub fn fits(&self, other: &Self) -> bool {
        self.cpu_millis <= other.cpu_millis
            && self.ram_mib <= other.ram_mib
            && self.scratch_mib <= other.scratch_mib
            && self.gpus <= other.gpus
    }
    pub fn valid(&self) -> bool {
        self.validate().is_ok()
    }
    /// Host limits are aggregate. Job and template validation still requires
    /// at most one physical device per task.
    pub fn valid_host(&self) -> bool {
        self.validate_host().is_ok()
    }
    fn validate(&self) -> Result<()> {
        self.validate_host()?;
        ensure!(self.gpus <= 1, "resources.gpus must be 0 or 1");
        Ok(())
    }
    fn validate_host(&self) -> Result<()> {
        ensure!(
            (1..=256000).contains(&self.cpu_millis),
            "resources.cpu_millis must be between 1 and 256,000"
        );
        ensure!(
            (16..=1048576).contains(&self.ram_mib),
            "resources.ram_mib must be between 16 and 1,048,576 MiB"
        );
        ensure!(
            (1..=65536).contains(&self.scratch_mib),
            "resources.scratch_mib must be between 1 and 65,536 MiB"
        );
        ensure!(self.gpus <= MAX_PROVIDER_GPUS, "too many GPU devices");
        Ok(())
    }
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    LineStats,
    WavFlac,
    VectorAdd,
    Embeddings,
}
impl Kind {
    pub fn id(self) -> &'static str {
        match self {
            Self::LineStats => "line-stats",
            Self::WavFlac => "wav-flac",
            Self::VectorAdd => "vector-add",
            Self::Embeddings => "embeddings",
        }
    }
    pub fn gpu(self) -> bool {
        matches!(self, Self::VectorAdd | Self::Embeddings)
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "kebab-case", deny_unknown_fields)]
pub enum Parameters {
    LineStats {},
    WavFlac { compression: u8 },
    VectorAdd { elements: u32, seed: u32 },
    Embeddings { max_tokens: u16 },
}
impl Parameters {
    pub fn kind(&self) -> Kind {
        match self {
            Self::LineStats {} => Kind::LineStats,
            Self::WavFlac { .. } => Kind::WavFlac,
            Self::VectorAdd { .. } => Kind::VectorAdd,
            Self::Embeddings { .. } => Kind::Embeddings,
        }
    }
    pub(crate) fn valid(&self) -> bool {
        match self {
            Self::WavFlac { compression } => *compression <= 8,
            Self::VectorAdd { elements, .. } => (1..=1048576).contains(elements),
            Self::Embeddings { max_tokens } => (1..=256).contains(max_tokens),
            _ => true,
        }
    }
}
record!(Shard {
    input_sha256: String,
    parameters: Parameters
});
#[derive(Debug, Clone, Copy, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum HardwareClass {
    CpuAny,
    #[serde(rename = "cpu-x86-64")]
    CpuX86_64,
    CpuAarch64,
    NvidiaExclusiveCompute,
    NvidiaVerifiedResult,
}
impl HardwareClass {
    pub fn allows_cpu(self, arch: &str) -> bool {
        matches!(
            (self, arch),
            (Self::CpuAny, "x86_64" | "aarch64")
                | (Self::CpuX86_64, "x86_64")
                | (Self::CpuAarch64, "aarch64")
        )
    }
}
record!(Quote {
    #[serde(default,skip_serializing_if="Option::is_none")] hardware_class:Option<HardwareClass>,
 #[serde(default,skip_serializing_if="Option::is_none")] gpu_board:Option<crate::gpu_tariff::GpuBoardTariff>,
 #[serde(default,skip_serializing_if="Option::is_none")] gpu_overflow:Option<crate::gpu_memory::OverflowTerms>,
    asset: String,
    meter: String,
    cpu_rate: i64,
    gpu_rate: i64,
    budget: i64
});
pub struct AttemptMaximum {
    pub cpu: i64,
    pub gpu: i64,
    pub total: i64,
}

impl Quote {
    pub const MAX_RATE: i64 = 1_000_000;

    pub fn is_gpu_result(&self) -> bool {
        self.asset == "contribution" && self.meter == "gpu-result-v1"
    }

    pub fn is_cpu_minimum(&self) -> bool {
        self.asset == "contribution" && self.meter == "cpu-v3"
    }

    pub fn uses_credit_floor(&self) -> bool {
        self.is_gpu_result() || self.is_cpu_minimum()
    }

    pub fn credit_share(&self, index: usize, count: usize) -> Option<CreditShare> {
        self.uses_credit_floor()
            .then_some(CreditShare { index, count })
    }

    /// Conservative hold for a single-task job.

    pub fn attempt_maximum(&self, r: &Resources, timeout_s: u32) -> Result<AttemptMaximum> {
        self.maximum_for(r, timeout_s, self.credit_share(0, 1).as_ref())
    }

    fn maximum_for(
        &self,
        r: &Resources,
        timeout_s: u32,
        share: Option<&CreditShare>,
    ) -> Result<AttemptMaximum> {
        ensure!(
            r.valid() && self.valid(r.gpus > 0),
            "invalid resource tariff"
        );
        ensure!(
            share.is_some() == self.uses_credit_floor(),
            "credit share missing or unexpected"
        );
        let floor = share.map(CreditShare::minimum).transpose()?.unwrap_or(0);
        let duration = i128::from(timeout_s) + 2;
        let cpu = (duration * i128::from(r.cpu_millis) * i128::from(self.cpu_rate) + 999) / 1000;
        let gpu = duration * i128::from(r.gpus) * i128::from(self.gpu_rate);
        let (cpu, gpu) = if self.is_gpu_result() {
            (0, i128::from(floor))
        } else {
            (cpu.max(i128::from(floor)), gpu)
        };
        Ok(AttemptMaximum {
            cpu: i64::try_from(cpu)?,
            gpu: i64::try_from(gpu)?,
            total: i64::try_from(cpu + gpu)?,
        })
    }
    pub fn class(&self, gpu: bool) -> HardwareClass {
        self.hardware_class.unwrap_or(if self.is_gpu_result() {
            HardwareClass::NvidiaVerifiedResult
        } else if gpu {
            HardwareClass::NvidiaExclusiveCompute
        } else {
            HardwareClass::CpuAny
        })
    }
    pub fn valid(&self, gpu: bool) -> bool {
        self.validate(gpu).is_ok()
    }
    fn validate(&self, gpu: bool) -> Result<()> {
        ensure!(
            match self.class(gpu) {
                HardwareClass::NvidiaVerifiedResult => gpu && self.is_gpu_result(),
                HardwareClass::NvidiaExclusiveCompute => gpu && !self.is_gpu_result(),
                _ => !gpu,
            },
            "quote.hardware_class must match the workload's CPU or GPU requirements"
        );
        ensure!(
            matches!(
                self.asset.as_str(),
                "owner" | "contribution" | "purchased-usd"
            ),
            "quote.asset must be owner, contribution or purchased-usd"
        );
        ensure!(
            gpu || self.gpu_board.is_none(),
            "quote.gpu_board is only valid for GPU jobs"
        );
        let meter_matches = if self.is_gpu_result() {
            gpu && self.gpu_board.is_none()
                && self.gpu_overflow.is_none()
                && self.cpu_rate == 0
                && self.gpu_rate == 0
        } else if self.gpu_board.is_some() {
            self.meter == "cpu+gpu-active-v2"
        } else if gpu {
            self.meter == "cpu+gpu-active-v1"
        } else {
            matches!(self.meter.as_str(), "cpu-v1" | "cpu-v2") || self.is_cpu_minimum()
        };
        ensure!(
            meter_matches,
            "quote.meter must match the workload and GPU pricing profile"
        );
        ensure!(
            (0..=Self::MAX_RATE).contains(&self.cpu_rate),
            "quote.cpu_rate must be between 0 and 1,000,000 millionths per second"
        );
        ensure!(
            (0..=Self::MAX_RATE).contains(&self.gpu_rate),
            "quote.gpu_rate must be between 0 and 1,000,000 millionths per second"
        );
        ensure!(
            (gpu && self.asset != "owner") || self.gpu_rate == 0,
            "quote.gpu_rate must be zero for CPU jobs and owner-funded jobs"
        );
        if let Some(board) = self.gpu_board {
            ensure!(
                self.gpu_rate == board.active_second_rate(),
                "quote.gpu_rate must match the configured GPU board rate"
            );
        }
        if let Some(terms) = &self.gpu_overflow {
            ensure!(
                gpu && self.gpu_board.is_some() && terms.valid(self.asset != "owner"),
                "invalid GPU overflow terms"
            );
            ensure!(
                self.asset != "owner" || !terms.charge_verified_usage,
                "owner-funded GPU work cannot charge for overflow"
            );
        }
        ensure!(self.budget >= 0, "quote.budget must be zero or greater");
        ensure!(
            self.asset != "owner" || self.cpu_rate == 0,
            "quote.cpu_rate must be zero for owner-funded jobs"
        );
        Ok(())
    }
}
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Confidentiality {
    #[default]
    RecipientEncrypted,
    AttestedHost,
}
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum ExecutionAssurance {
    #[default]
    VerifiedResult,
    FreshAttestedExecution,
}
record!(JobDef { version:u16, #[serde(default)] execution_assurance:ExecutionAssurance, #[serde(default)] confidentiality:Confidentiality, template:String, template_version:u32, tasks:Vec<Shard>, concurrency:u16, retries:u8, timeout_s:u32, max_start_delay_s:u32, resources:Resources, #[serde(default,skip_serializing_if="Option::is_none")] gpu_vram_mib:Option<u32>, pool:String, isolation:String, quote:Quote, max_output_bytes:u32 });

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, JsonSchema, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum JobCopySelection {
    #[default]
    All,
    Missed,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct JobCopyOptions {
    #[serde(default)]
    pub selection: JobCopySelection,
}
fn valid_gpu_vram(requirement: Option<u32>, gpu: bool) -> bool {
    requirement
        .is_none_or(|mib| gpu && (1..=crate::gpu_memory::MAX_VRAM_REQUIREMENT_MIB).contains(&mib))
}

pub const CREDIT: i64 = 1_000_000;
record!(CreditShare {
    index: usize,
    count: usize
});

impl CreditShare {
    /// Allocate indivisible microcredits to the lowest original shard indices.
    pub fn minimum(&self) -> Result<i64> {
        ensure!(
            (1..=10000).contains(&self.count) && self.index < self.count,
            "invalid credit share"
        );
        let count = self.count as i64;
        Ok(CREDIT / count + i64::from((self.index as i64) < CREDIT % count))
    }
}

impl JobDef {
    pub fn first_maximum(&self) -> Result<AttemptMaximum> {
        self.quote.maximum_for(
            &self.resources,
            self.timeout_s,
            self.quote.credit_share(0, self.tasks.len()).as_ref(),
        )
    }

    pub fn run_maximum(&self) -> Result<i64> {
        let count = self.tasks.len();
        ensure!((1..=10000).contains(&count), "invalid array length");
        // The last share is rounded down. The job floor restores any
        // indivisible microcredits assigned to earlier indices.
        let last = self.quote.maximum_for(
            &self.resources,
            self.timeout_s,
            self.quote.credit_share(count - 1, count).as_ref(),
        )?;
        let total = last
            .total
            .checked_mul(count as i64)
            .context("job maximum overflow")?;
        Ok(if self.quote.uses_credit_floor() {
            total.max(CREDIT)
        } else {
            total
        })
    }

    pub fn validate(&self) -> Result<()> {
        self.validate_common(self.tasks.len())?;
        for (index, shard) in self.tasks.iter().enumerate() {
            self.validate_shard(index, shard)?;
        }
        self.quote.validate(self.resources.gpus > 0)
    }

    /// Validates a dispatch projection containing one shard from a previously admitted job.
    /// `task_count` is the original array length and `index` is the shard's zero-based position.
    pub fn validate_for_dispatch(&self, task_count: usize, index: usize) -> Result<()> {
        self.validate_common(task_count)?;
        let [shard] = self.tasks.as_slice() else {
            bail!("dispatch must contain exactly one task");
        };
        ensure!(index < task_count, "dispatch task index is out of bounds");
        self.validate_shard(index, shard)?;
        self.quote.validate(self.resources.gpus > 0)
    }

    fn validate_common(&self, task_count: usize) -> Result<()> {
        ensure!(
            self.execution_assurance == ExecutionAssurance::VerifiedResult,
            "fresh attested execution is unavailable"
        );
        ensure!(
            self.confidentiality == Confidentiality::RecipientEncrypted,
            "attested host confidentiality profile unavailable"
        );
        ensure!(self.version == 1, "version must be 1");
        ensure!(
            self.template_version > 0,
            "template_version must be greater than zero"
        );
        ensure!(
            name_ok(&self.pool),
            "pool must use 1–128 lowercase letters, digits, dots, hyphens or underscores"
        );
        ensure!(
            (1..=10000).contains(&task_count),
            "tasks must contain 1 to 10,000 entries"
        );
        ensure!(
            self.concurrency > 0 && self.concurrency as usize <= task_count,
            "concurrency must be between 1 and the number of tasks ({})",
            task_count
        );
        ensure!(self.retries <= 3, "retries must be between 0 and 3");
        ensure!(
            self.quote.gpu_overflow.is_none() || self.retries < crate::gpu_memory::MAX_ATTEMPTS,
            "GPU overflow allows at most two retries per task"
        );
        ensure!(
            (1..=3600).contains(&self.timeout_s),
            "timeout_s must be between 1 and 3,600 seconds"
        );
        ensure!(
            (1..=86400).contains(&self.max_start_delay_s),
            "max_start_delay_s must be between 1 and 86,400 seconds"
        );
        ensure!(
            (1..=MAX_BLOB as u32).contains(&self.max_output_bytes),
            "max_output_bytes must be between 1 and {MAX_BLOB} bytes"
        );
        self.resources.validate()?;
        if self.quote.uses_credit_floor() {
            ensure!(
                self.quote.budget >= CREDIT,
                "contribution jobs require a spending cap of at least one credit"
            );
        }
        if self.quote.is_gpu_result() {
            ensure!(
                self.template == "vector-add" && self.template_version == 1 && self.retries == 0,
                "fixed-price GPU jobs require vector-add/1 and zero retries"
            );
        }
        ensure!(
            valid_gpu_vram(self.gpu_vram_mib, self.resources.gpus > 0),
            "gpu_vram_mib must be a positive GPU-only memory requirement of at most 1048576 MiB"
        );
        ensure!(
            self.resources.gpus == 0
                || self.quote.asset == "owner"
                || self.quote.is_gpu_result()
                || self
                    .quote
                    .gpu_board
                    .is_some_and(|board| board.prices_compute_and_memory()),
            "paid GPU submissions require a board-specific compute and VRAM tariff"
        );
        Ok(())
    }

    fn validate_shard(&self, index: usize, t: &Shard) -> Result<()> {
        let k = t.parameters.kind();
        ensure!(
            hash_ok(&t.input_sha256),
            "Task {} input_sha256 must be a 64-character lowercase SHA-256 digest",
            index + 1
        );
        ensure!(
            self.template == k.id(),
            "Task {} parameters.kind must match template",
            index + 1
        );
        if !t.parameters.valid() {
            let limit = match k {
                Kind::WavFlac => "compression must be between 0 and 8",
                Kind::VectorAdd => "elements must be between 1 and 1,048,576",
                Kind::Embeddings => "max_tokens must be between 1 and 256",
                Kind::LineStats => "only accepts the workload kind",
            };
            bail!("Task {} parameters.{limit}", index + 1);
        }
        let gpus = u8::from(k.gpu());
        let isolation = if k.gpu() {
            "runsc-nvidia-v1"
        } else {
            "runsc-cpu-v1"
        };
        ensure!(
            self.resources.gpus == gpus,
            "resources.gpus must be {gpus} for this workload"
        );
        ensure!(
            self.isolation == isolation,
            "isolation must be {isolation} for this workload"
        );
        Ok(())
    }
}
record!(Template {
    kind: Kind,
    version: u32,
    image: String,
    publisher: String,
    sbom_sha256: String,
    provenance_sha256: String,
    license: String,
    max: Resources,
    timeout_s: u32,
    output_bytes: u32
});
impl Template {
    pub fn validate(&self) -> Result<()> {
        let (repo, h) = self
            .image
            .rsplit_once("@sha256:")
            .ok_or_else(|| anyhow::anyhow!("digest required"))?;
        ensure!(
            repo.len() < 256
                && repo.contains('/')
                && repo.split('/').all(|part| {
                    part.as_bytes()
                        .first()
                        .is_some_and(u8::is_ascii_alphanumeric)
                        && part
                            .as_bytes()
                            .last()
                            .is_some_and(u8::is_ascii_alphanumeric)
                })
                && repo
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"./-_:".contains(&b))
                && hash_ok(h),
            "invalid repository or digest"
        );
        ensure!(
            self.version > 0
                && name_ok(&self.publisher)
                && hash_ok(&self.sbom_sha256)
                && hash_ok(&self.provenance_sha256)
                && !self.license.is_empty()
                && self.license.len() <= 512
                && self
                    .license
                    .bytes()
                    .all(|b| b.is_ascii_graphic() || b == b' ')
                && self.max.valid()
                && self.max.gpus == u8::from(self.kind.gpu())
                && (1..=3600).contains(&self.timeout_s)
                && (1..=MAX_BLOB as u32).contains(&self.output_bytes),
            "invalid template review"
        );
        Ok(())
    }
}
record!(WindowClip {
    opens_after_seconds: u32,
    closes_before_seconds: u32
});
pub const MAX_PROVIDER_DATE_EXCEPTIONS: usize = 24;
record!(DateException {
    from: CalendarDate,
    through: CalendarDate
});

impl DateException {
    pub fn valid(&self) -> bool {
        self.from.0.year() >= 2000
            && self.through.0.year() <= 9998
            && (0..366).contains(&(self.through.0 - self.from.0).whole_days())
    }

    fn interval(&self, zone: &TimeZone) -> Result<SharingInterval> {
        ensure!(self.valid(), "invalid local date exception");
        let boundary = |day: CalendarDate, later: bool| -> Result<UtcInstant> {
            let midnight = day.0.midnight().assume_utc();
            let civil =
                TimeZone::UTC.to_datetime(Timestamp::from_second(midnight.unix_timestamp())?);
            let choice = zone.to_ambiguous_timestamp(civil);
            // If midnight is repeated or skipped, err on the side of keeping admission closed.
            let time = if later {
                choice.later()?
            } else {
                choice.earlier()?
            };
            UtcInstant::from_timestamp(time.as_second(), 0)
                .context("invalid date exception boundary")
        };
        let after = self
            .through
            .next_day()
            .context("date exception exceeds calendar")?;
        Ok((boundary(self.from, false)?, boundary(after, true)?))
    }
}

type SharingInterval = (UtcInstant, UtcInstant);

fn excluding_dates(
    (mut start, end): SharingInterval,
    closed_dates: &[SharingInterval],
) -> impl Iterator<Item = SharingInterval> + '_ {
    let mut closed_dates = closed_dates.iter().copied();
    std::iter::from_fn(move || {
        for (closed, reopens) in closed_dates.by_ref() {
            if start >= end || closed >= end {
                break;
            }
            if reopens > start {
                let open = start;
                start = reopens;
                if open < closed {
                    return Some((open, closed));
                }
            }
        }
        let remaining = (start < end).then_some((start, end));
        start = end;
        remaining
    })
}

record!(Window {
    weekdays:Vec<u32>, start:WallTime, end:WallTime,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    clip:Option<WindowClip>
});
impl Window {
    pub fn allows_clip(&self, clip: &WindowClip) -> bool {
        let start = self.start.seconds_since_midnight();
        let end = self.end.seconds_since_midnight();
        let duration = if self.end <= self.start {
            end + 86_400
        } else {
            end
        } - start;
        clip.opens_after_seconds
            .checked_add(clip.closes_before_seconds)
            .is_some_and(|removed| removed < duration)
            && self.clip.as_ref().is_none_or(|existing| {
                clip.opens_after_seconds >= existing.opens_after_seconds
                    && clip.closes_before_seconds >= existing.closes_before_seconds
            })
    }

    fn interval(&self, date: CalendarDate, zone: &TimeZone) -> Option<(UtcInstant, UtcInstant)> {
        if !self
            .weekdays
            .contains(&u32::from(date.0.weekday().number_from_monday()))
        {
            return None;
        }
        let end = if self.end <= self.start {
            date.next_day()?
        } else {
            date
        };
        let wall_start = date.0.with_time(self.start.0);
        let wall_end = end.0.with_time(self.end.0);
        let mut start = window_boundary(wall_start, zone, true)?;
        let mut end = window_boundary(wall_end, zone, false)?;
        if let Some(clip) = &self.clip {
            if !self.allows_clip(clip) {
                return None;
            }
            // Resolve the original window first. A shortened window must never open
            // on a date the administrator's window skipped at a DST boundary.
            let later_start =
                wall_start.checked_add(Duration::seconds(i64::from(clip.opens_after_seconds)))?;
            let earlier_end =
                wall_end.checked_sub(Duration::seconds(i64::from(clip.closes_before_seconds)))?;
            start = start.max(window_boundary(later_start, zone, true)?);
            end = end.min(window_boundary(earlier_end, zone, false)?);
        }
        (start < end).then_some((start, end))
    }
}

fn window_boundary(wall: PrimitiveDateTime, zone: &TimeZone, opening: bool) -> Option<UtcInstant> {
    let as_utc = wall.assume_utc();
    let civil = TimeZone::UTC.to_datetime(Timestamp::from_second(as_utc.unix_timestamp()).ok()?);
    let choice = zone.to_ambiguous_timestamp(civil);
    // A skipped boundary closes the window. During a fold, choose the narrower interval.
    let instant = match choice.offset() {
        AmbiguousOffset::Gap { .. } => return None,
        _ if opening => choice.later().ok()?,
        _ => choice.earlier().ok()?,
    };
    UtcInstant::from_timestamp(instant.as_second(), as_utc.nanosecond())
}

fn availability_local(now: UtcInstant, zone: &TimeZone) -> Result<LocalInstant> {
    let offset = zone.to_offset(Timestamp::from_second(now.timestamp())?);
    now.at_offset(offset.seconds())
}

pub struct Availability {
    pub inside_hours: bool,
    pub local_date: CalendarDate,
    pub date_exception_active: bool,
    pub next_change: Option<LocalInstant>,
    pub finish_by: Option<LocalInstant>,
}
/// A missing field preserves the terms of local policies written before cpu-v2.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum PaidCpuMeter {
    #[default]
    #[serde(rename = "cpu-v1")]
    PerAttempt,
    #[serde(rename = "cpu-v2")]
    Accumulated,
    #[serde(rename = "cpu-v3")]
    JobMinimum,
}

impl PaidCpuMeter {
    pub fn name(self) -> &'static str {
        match self {
            Self::PerAttempt => "cpu-v1",
            Self::Accumulated => "cpu-v2",
            Self::JobMinimum => "cpu-v3",
        }
    }
}

record!(RateFloor { cpu: u32, gpu: u32 });
record!(AssetRateFloors {
    #[serde(default, skip_serializing_if="Option::is_none")] contribution: Option<RateFloor>,
    #[serde(default, rename="purchased-usd", skip_serializing_if="Option::is_none")] purchased_usd: Option<RateFloor>
});
record!(Policy { revision:u64, owner:Uuid, organizations:BTreeSet<Uuid>, pools:BTreeSet<String>, templates:BTreeSet<String>, images:BTreeSet<String>, profiles:BTreeSet<String>, gpu_uuids:BTreeSet<String>, limits:Resources, concurrency:u16, max_seconds:u32, timezone:String, windows:Vec<Window>, #[serde(default, skip_serializing_if = "Vec::is_empty")] date_exceptions:Vec<DateException>, finish_before_close:bool, assets:BTreeSet<String>, #[serde(default)] paid_cpu_meter:PaidCpuMeter, #[serde(default,skip_serializing_if="std::ops::Not::not")] paid_gpu_results:bool, min_cpu_rate:i64, min_gpu_rate:i64, #[serde(default,skip_serializing_if="Option::is_none")] asset_rate_floors:Option<AssetRateFloors>, paused:bool });
record!(Manifest { protocol:u16, node:Uuid, tenant:Uuid, job:Uuid, occurrence:Uuid, task:Uuid, attempt:Uuid, fence:i64, #[serde(default,skip_serializing_if="Option::is_none")] credit_share:Option<CreditShare>, template:Template, shard:Shard, pool:String, isolation:String, resources:Resources, #[serde(default,skip_serializing_if="Option::is_none")] gpu_vram_mib:Option<u32>, gpu_uuids:Vec<String>, quote:Quote, max_output_bytes:u32, output:String, timeout_s:u32, recovery_s:u16, result_recipient:String, issued:UtcInstant, launch_by:UtcInstant, expires:UtcInstant });

impl Manifest {
    pub fn maximum(&self) -> Result<i64> {
        Ok(self
            .quote
            .maximum_for(&self.resources, self.timeout_s, self.credit_share.as_ref())?
            .total)
    }

    pub fn result_tariff(&self) -> bool {
        self.quote.is_gpu_result()
            && self.template.kind == Kind::VectorAdd
            && self.template.version == 1
            && self.quote.valid(true)
            && self
                .credit_share
                .as_ref()
                .is_some_and(|s| s.minimum().is_ok())
            && self.quote.budget >= CREDIT
    }
}

impl Policy {
    pub fn accepts_result_gpu(&self) -> bool {
        self.paid_gpu_results
            && self.assets.contains("contribution")
            && self.accepts_rates("contribution", 0, Some(0))
    }

    fn closed_dates(&self, zone: &TimeZone) -> Result<Vec<SharingInterval>> {
        let mut intervals = self
            .date_exceptions
            .iter()
            .map(|exception| exception.interval(zone))
            .collect::<Result<Vec<_>>>()?;
        intervals.sort_unstable();
        Ok(intervals)
    }

    fn windows_on<'a>(
        &'a self,
        day: CalendarDate,
        zone: &'a TimeZone,
        closed_dates: &'a [SharingInterval],
    ) -> impl Iterator<Item = SharingInterval> + 'a {
        self.windows
            .iter()
            .filter_map(move |window| window.interval(day, zone))
            .flat_map(move |interval| excluding_dates(interval, closed_dates))
    }

    /// Admission only needs the active window, including one opened yesterday.
    /// A later overlapping window cannot authorize a longer job until it opens.
    fn window_allows(&self, now: UtcInstant, finish: UtcInstant) -> Result<bool> {
        let zone = crate::schedule::bundled_zone(&self.timezone)
            .context("invalid local policy timezone")?;
        let today = availability_local(now, &zone)?.date();
        let closed_dates = self.closed_dates(&zone)?;
        Ok([today.previous_day(), Some(today)]
            .into_iter()
            .flatten()
            .flat_map(|day| self.windows_on(day, &zone, &closed_dates))
            .any(|(start, end)| {
                start <= now && now < end && (!self.finish_before_close || finish <= end)
            }))
    }

    /// Cheap poll-time gate. Each actual dispatch still needs full policy evaluation.
    pub fn can_offer_at(&self, now: UtcInstant, earliest_finish: UtcInstant) -> Result<bool> {
        if self.paused || self.concurrency == 0 || self.max_seconds == 0 || earliest_finish <= now {
            return Ok(false);
        }
        self.window_allows(now, earliest_finish)
    }

    /// Upcoming change in uninterrupted sharing hours, distinct from the
    /// latest close that can authorize a new attempt at the current instant.
    pub fn availability(&self, now: UtcInstant) -> Result<Availability> {
        let zone = crate::schedule::bundled_zone(&self.timezone)
            .context("invalid local policy timezone")?;
        let today = availability_local(now, &zone)?.date();
        let closed_dates = self.closed_dates(&zone)?;
        let mut intervals: Vec<_> = (-1..=8)
            .filter_map(|offset| {
                today
                    .0
                    .checked_add(Duration::days(offset))
                    .map(CalendarDate)
            })
            .flat_map(|day| self.windows_on(day, &zone, &closed_dates))
            .filter(|(_, end)| *end > now)
            .collect();
        intervals.sort_unstable();
        let active_end = intervals
            .iter()
            .take_while(|(start, _)| *start <= now)
            .map(|(_, end)| *end)
            .max();

        let next_change = match active_end {
            Some(mut close) => {
                for (start, end) in intervals {
                    if start > close {
                        break;
                    }
                    close = close.max(end);
                }
                Some(close)
            }
            None => intervals.first().map(|(start, _)| *start),
        };
        let local = |time| availability_local(time, &zone);
        Ok(Availability {
            inside_hours: active_end.is_some(),
            local_date: today,
            date_exception_active: closed_dates
                .iter()
                .any(|(closed, reopens)| *closed <= now && now < *reopens),
            next_change: next_change
                .filter(|time| *time - now <= Duration::days(7))
                .map(local)
                .transpose()?,
            finish_by: active_end
                .filter(|_| self.finish_before_close)
                .map(local)
                .transpose()?,
        })
    }
}
impl Policy {
    /// Test registration against the same price floors as an actual dispatch.
    pub fn accepts_contribution_cpu(&self) -> bool {
        self.assets.contains("contribution")
            && self.accepts_rates("contribution", Quote::MAX_RATE, None)
    }

    /// Checks rate floors only. Dispatch still requires full policy evaluation.
    pub fn accepts_rates(&self, asset: &str, cpu_rate: i64, gpu_rate: Option<i64>) -> bool {
        if self.min_cpu_rate < 0
            || self.min_gpu_rate < 0
            || cpu_rate < self.min_cpu_rate
            || gpu_rate.is_some_and(|rate| rate < self.min_gpu_rate)
        {
            return false;
        }
        let Some(floors) = &self.asset_rate_floors else {
            return true;
        };
        let floor = match asset {
            "owner" => return true,
            "contribution" => &floors.contribution,
            "purchased-usd" => &floors.purchased_usd,
            _ => return false,
        };
        floor.as_ref().is_some_and(|floor| {
            cpu_rate >= i64::from(floor.cpu)
                && gpu_rate.is_none_or(|rate| rate >= i64::from(floor.gpu))
        })
    }
}
pub trait PolicyEvaluator {
    fn evaluate(&self, m: &Manifest, now: UtcInstant) -> Result<()>;
}
impl PolicyEvaluator for Policy {
    fn evaluate(&self, m: &Manifest, now: UtcInstant) -> Result<()> {
        m.template.validate()?;
        ensure!(
            m.quote.gpu_board.is_none(),
            "board-specific GPU dispatch requires qualified device attribution"
        );
        ensure!(
            m.protocol == crate::PROTOCOL
                && (120..=300).contains(&m.recovery_s)
                && m.fence > 0
                && m.issued <= now
                && now < m.launch_by
                && m.launch_by <= m.expires
                && m.launch_by - m.issued <= Duration::seconds(30)
                && m.expires - m.issued <= Duration::seconds(i64::from(m.timeout_s) + 30),
            "expired or invalid manifest lifetime"
        );
        ensure!(
            !self.paused
                && self.concurrency > 0
                && self.organizations.contains(&m.tenant)
                && self.pools.contains(&m.pool),
            "node paused or tenant/pool denied"
        );
        ensure!(
            self.templates
                .contains(&format!("{}/{}", m.template.kind.id(), m.template.version))
                && self.images.contains(&m.template.image)
                && self.profiles.contains(&m.isolation),
            "template, digest or runtime denied"
        );
        ensure!(
            m.shard.parameters.kind() == m.template.kind
                && m.shard.parameters.valid()
                && hash_ok(&m.shard.input_sha256)
                && m.resources.valid()
                && m.resources.fits(&self.limits)
                && m.resources.fits(&m.template.max)
                && m.timeout_s > 0
                && m.timeout_s <= self.max_seconds.min(m.template.timeout_s)
                && m.max_output_bytes > 0
                && m.max_output_bytes <= m.template.output_bytes,
            "resources or parameters denied"
        );
        let gpu = m.template.kind.gpu();
        ensure!(
            m.resources.gpus == u8::from(gpu)
                && valid_gpu_vram(m.gpu_vram_mib, gpu)
                && m.gpu_uuids.len() == usize::from(m.resources.gpus)
                && m.gpu_uuids.iter().all(|g| self.gpu_uuids.contains(g))
                && m.isolation
                    == if gpu {
                        "runsc-nvidia-v1"
                    } else {
                        "runsc-cpu-v1"
                    },
            "device or profile denied"
        );
        ensure!(
            m.quote.valid(gpu)
                && self.assets.contains(&m.quote.asset)
                && (m.quote.asset == "owner"
                    || (!gpu && m.quote.meter == self.paid_cpu_meter.name())
                    || (gpu && self.accepts_result_gpu() && m.result_tariff()))
                && self.accepts_rates(
                    &m.quote.asset,
                    m.quote.cpu_rate,
                    gpu.then_some(m.quote.gpu_rate)
                )
                && ((m.quote.asset == "owner") == (self.owner == m.tenant)),
            "rate or payment asset denied"
        );
        ensure!(
            m.maximum()? <= m.quote.budget
                && (!m.quote.uses_credit_floor() || m.quote.budget >= CREDIT),
            "attempt exceeds authorized budget"
        );
        ensure!(
            result_recipient_ok(&m.result_recipient),
            "invalid encryption recipient"
        );
        ensure!(
            m.output == format!("attempts/{}/{}/result", m.tenant, m.attempt),
            "output destination denied"
        );
        ensure!(
            self.window_allows(now, m.expires)?,
            "outside local availability window"
        );
        Ok(())
    }
}
pub fn line_stats(input: &[u8]) -> Result<Vec<u8>> {
    ensure!(input.len() <= MAX_BLOB, "input too large");
    let text = std::str::from_utf8(input)?;
    let value = serde_json::json!({"bytes":input.len(),"lines":text.lines().count(),"words":text.split_whitespace().count(),"sha256":digest(input)});
    Ok(serde_json::to_vec(&value)?)
}

/// Node and attempt identify the cgroup, container and watchdogs on a provider.
pub fn workload_name(node: Uuid, attempt: Uuid) -> String {
    format!("cp-{node}-{attempt}")
}
