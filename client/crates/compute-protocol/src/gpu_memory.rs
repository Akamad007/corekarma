//! Scoped evidence and retry terms for qualified NVIDIA memory failures.
use crate::{
    cpu::CpuBandwidth,
    domain::{Manifest, Quote},
    gpu_tariff::{GpuBoardTariff, NvidiaBoard},
    usage::price,
    wire::TerminationRecord,
};
use anyhow::{Result, ensure};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub const PROOF_PURPOSE: &str = "supervisor-gpu-memory-exhausted-v1";
pub const DEFERRED_PURPOSE: &str = "supervisor-gpu-vram-deferred-v1";
pub const MAX_ATTEMPTS: u8 = 3;
pub const DEFAULT_VRAM_REQUIREMENT_MIB: u32 = 4096;
pub const MAX_VRAM_REQUIREMENT_MIB: u32 = 1024 * 1024;

/// Round up to the next MiB so a fractional threshold never admits too early.
pub const fn start_vram_mib(requirement_mib: u32) -> u32 {
    requirement_mib - requirement_mib / 10
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OverflowTerms {
    pub charge_verified_usage: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub retry_boards: Vec<GpuBoardTariff>,
}

impl OverflowTerms {
    pub fn retry_board_pricing(&self) -> Vec<serde_json::Value> {
        self.retry_boards
            .iter()
            .map(|offer| offer.breakdown())
            .collect()
    }

    pub(crate) fn valid(&self, paid: bool) -> bool {
        self.retry_boards.len() <= 8
            && self.retry_boards.iter().enumerate().all(|(index, offer)| {
                (if paid {
                    offer.prices_compute_and_memory()
                } else {
                    offer.compute_unit_rate == 0 && offer.vram_gib_rate == 0
                }) && offer.active_second_rate() <= 1_000_000
                    && !self.retry_boards[..index]
                        .iter()
                        .any(|previous| previous.board == offer.board)
            })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RetryClass {
    SameVram,
    LargerVram,
}

pub fn retry_class(attempts: i64, overflows: i64, retries: u8) -> Option<RetryClass> {
    if attempts < 1 || attempts >= i64::from((1 + retries.min(2)).min(MAX_ATTEMPTS)) {
        return None;
    }
    match overflows {
        1 => Some(RetryClass::SameVram),
        2 => Some(RetryClass::LargerVram),
        _ => None,
    }
}

impl RetryClass {
    pub fn allows(self, failed: NvidiaBoard, candidate: NvidiaBoard) -> bool {
        let previous = failed.spec().vram_gib;
        let next = candidate.spec().vram_gib;
        match self {
            Self::SameVram => next == previous,
            Self::LargerVram => next > previous,
        }
    }

    pub fn quotes(self, original: &Quote, failed: NvidiaBoard) -> Vec<Quote> {
        let Some(initial) = original.gpu_board else {
            return Vec::new();
        };
        let fallbacks = original
            .gpu_overflow
            .iter()
            .flat_map(|terms| terms.retry_boards.iter().copied());
        std::iter::once(initial)
            .chain(fallbacks.filter(|offer| offer.board != initial.board))
            .filter(|offer| self.allows(failed, offer.board))
            .map(|offer| Quote {
                gpu_board: Some(offer),
                gpu_rate: offer.active_second_rate(),
                ..original.clone()
            })
            .collect()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GpuMemoryFailure {
    pub termination: TerminationRecord,
    pub gpu_uuid: String,
    pub usable_vram_mib: u32,
    pub cpu_us: Option<i64>,
    pub gpu_coverage_us: i64,
    pub gpu_active_pct_us: i64,
}

impl GpuMemoryFailure {
    /// Only a qualified supervisor may produce this evidence after cleanup.
    /// The caller also validates the dispatch's execution window against server time.
    pub fn verify_usage(&self, manifest: &Manifest, elapsed_us: i64) -> Result<i64> {
        let board = manifest
            .quote
            .gpu_board
            .ok_or_else(|| anyhow::anyhow!("unpriced GPU board"))?;
        self.verify_bounds(manifest, elapsed_us, board.board.spec().vram_gib)
    }

    pub fn verify_owner_usage(
        &self,
        manifest: &Manifest,
        elapsed_us: i64,
        vram_gib: u32,
    ) -> Result<i64> {
        ensure!(
            (manifest.quote.asset == "owner" || manifest.result_tariff())
                && manifest.quote.gpu_board.is_none()
                && manifest.quote.gpu_overflow.is_none()
                && manifest.isolation == crate::wire::GPU_PROFILE
                && manifest.template.kind.gpu()
                && crate::wire::gpu_uuid(&self.gpu_uuid),
            "invalid owner GPU memory report"
        );
        self.verify_bounds(manifest, elapsed_us, vram_gib)
    }

    fn verify_bounds(&self, manifest: &Manifest, elapsed_us: i64, vram_gib: u32) -> Result<i64> {
        ensure!(
            self.termination == TerminationRecord::for_manifest(manifest)?
                && manifest.resources.gpus == 1
                && manifest.gpu_uuids.as_slice() == [self.gpu_uuid.as_str()]
                && manifest.quote.valid(true),
            "GPU memory failure does not match its dispatch"
        );
        ensure!(
            self.usable_vram_mib > 0 && self.usable_vram_mib <= vram_gib.saturating_mul(1024),
            "invalid GPU memory measurement"
        );
        let execution_us = elapsed_us.min(i64::from(manifest.timeout_s) * 1_000_000);
        let cpu_us = self.cpu_us.unwrap_or(0);
        ensure!(
            CpuBandwidth::plausible(cpu_us, manifest.resources.cpu_millis, execution_us)
                && (0..=execution_us).contains(&self.gpu_coverage_us)
                && (0..=i128::from(self.gpu_coverage_us) * 100)
                    .contains(&i128::from(self.gpu_active_pct_us)),
            "GPU memory failure usage exceeds measured coverage or execution bounds"
        );
        if !manifest
            .quote
            .gpu_overflow
            .as_ref()
            .is_some_and(|terms| terms.charge_verified_usage)
        {
            return Ok(0);
        }
        price(
            cpu_us,
            i128::from(self.gpu_active_pct_us),
            manifest.quote.cpu_rate,
            manifest.quote.gpu_rate,
        )
    }
}
