use crate::clock::CalendarDate;
use crate::domain::{Quote, Resources};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const USAGE_CSV_FILENAME: &str = "compute-pool-usage.csv";
pub const USAGE_CSV_CONTENT_TYPE: &str = "text/csv; charset=utf-8";

#[derive(Clone, Copy, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum UsageRole {
    Consumer,
    Provider,
}

impl UsageRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Consumer => "consumer",
            Self::Provider => "provider",
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum UsageAsset {
    Owner,
    Contribution,
    PurchasedUsd,
}

impl UsageAsset {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::Contribution => "contribution",
            Self::PurchasedUsd => "purchased-usd",
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UsageSearch {
    /// Exact job ID from the job or usage details.
    pub job: Option<Uuid>,
    /// Exact machine ID owned by this account. Includes self-owned work on the machine.
    pub machine: Option<Uuid>,
    /// Literal text in a job ID or in a job name owned by this account, up to 128 characters.
    pub q: Option<String>,
    /// Whether this account owned the job or provided compute.
    pub role: Option<UsageRole>,
    /// The attempt's funding asset, including owner-only compute.
    pub asset: Option<UsageAsset>,
    /// First UTC assignment date to include (YYYY-MM-DD).
    pub from: Option<CalendarDate>,
    /// Last UTC assignment date to include (YYYY-MM-DD).
    pub through: Option<CalendarDate>,
    /// Continue with the next_after attempt ID from the same search.
    pub after: Option<Uuid>,
}

/// Finish v1 contains only a CPU reading. Other tariffs require their own
/// independently qualified meter and receipt before they can settle.
pub fn cpu_receipt_charge(resources: &Resources, quote: &Quote, cpu_us: i64) -> Result<i64> {
    ensure!(quote.meter == "cpu-v1", "cpu-v2 requires explicit carry");
    Ok(cpu_settlement(resources, quote, cpu_us, 0)?.0)
}

/// Returns (whole micro-units, millionths of one micro-unit carried forward).
pub fn cpu_settlement(
    resources: &Resources,
    quote: &Quote,
    cpu_us: i64,
    carry: i64,
) -> Result<(i64, i64)> {
    ensure!(!quote.uses_credit_floor(), "signed task share required");
    measured_cpu(resources, quote, cpu_us, carry, 0)
}

/// Recompute the price from a signed attempt. Only accepted results reach capture.
pub fn accepted_charge(m: &crate::domain::Manifest, cpu_us: i64, carry: i64) -> Result<(i64, i64)> {
    let maximum = m.maximum()?;
    ensure!(
        maximum <= m.quote.budget && cpu_us >= 0,
        "invalid usage or budget"
    );
    if m.quote.is_gpu_result() {
        ensure!(m.result_tariff() && carry == 0, "invalid GPU result tariff");
        return Ok((maximum, 0));
    }
    let minimum = m
        .credit_share
        .as_ref()
        .map(crate::domain::CreditShare::minimum)
        .transpose()?
        .unwrap_or(0);
    measured_cpu(&m.resources, &m.quote, cpu_us, carry, minimum)
}

fn measured_cpu(
    resources: &Resources,
    quote: &Quote,
    cpu_us: i64,
    carry: i64,
    minimum: i64,
) -> Result<(i64, i64)> {
    ensure!(
        resources.valid() && resources.gpus == 0 && quote.valid(false),
        "CPU receipt and tariff differ"
    );
    ensure!(
        cpu_us >= 0 && (0..1_000_000).contains(&carry),
        "invalid CPU measurement or carry"
    );
    ensure!(
        carry == 0
            || ((quote.meter == "cpu-v2" || quote.is_cpu_minimum()) && quote.asset != "owner"),
        "unexpected carry"
    );
    // Apply the floor before carry so sub-minimum usage cannot be charged again.
    let measured = i128::from(cpu_us) * i128::from(quote.cpu_rate);
    let numerator = measured.max(i128::from(minimum) * 1_000_000) + i128::from(carry);
    let remainder = if quote.meter == "cpu-v2" || quote.is_cpu_minimum() {
        (numerator % 1_000_000) as i64
    } else {
        0
    };
    Ok((i64::try_from(numerator / 1_000_000)?, remainder))
}

/// Tariff unit is one millionth of the named asset per resource second.
pub fn price(cpu_us: i64, gpu_pct_us: i128, cpu_rate: i64, gpu_rate: i64) -> Result<i64> {
    ensure!(
        cpu_us >= 0 && gpu_pct_us >= 0 && cpu_rate >= 0 && gpu_rate >= 0,
        "negative meter or rate"
    );
    let n = i128::from(cpu_us)
        .checked_mul(100)
        .and_then(|n| n.checked_mul(cpu_rate.into()))
        .and_then(|n| n.checked_add(gpu_pct_us.checked_mul(gpu_rate.into())?))
        .ok_or_else(|| anyhow::anyhow!("tariff overflow"))?;
    Ok(i64::try_from(n / 100_000_000)?)
}
#[derive(Default, Debug)]
pub struct GpuUsage {
    pub allocated_us: i64,
    pub covered_us: i64,
    pub active_pct_us: i128,
}
impl GpuUsage {
    pub fn add(&mut self, us: i64, pct: Option<u32>) -> Result<()> {
        ensure!(us > 0 && pct.is_none_or(|p| p <= 100), "invalid interval");
        self.allocated_us = self
            .allocated_us
            .checked_add(us)
            .ok_or_else(|| anyhow::anyhow!("interval overflow"))?;
        if let Some(p) = pct {
            self.covered_us += us;
            self.active_pct_us += i128::from(us) * i128::from(p)
        }
        Ok(())
    }
}
