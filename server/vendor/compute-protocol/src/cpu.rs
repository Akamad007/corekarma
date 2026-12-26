//! CPU bandwidth shared by the cgroup, Docker and receipt validation.

const STANDARD_PERIOD_MS: u32 = 100;
const MIN_QUOTA_US: u32 = 1_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CpuBandwidth {
    pub quota_us: i64,
    pub period_us: i64,
}

impl CpuBandwidth {
    /// Linux requires at least 1 ms of quota. For 1 to 9 millicores use
    /// the shortest whole-ms period that preserves the exact CPU share.
    pub fn for_millicores(millicores: u32) -> Option<Self> {
        if millicores == 0 {
            return None;
        }
        let period_ms = MIN_QUOTA_US.div_ceil(millicores).max(STANDARD_PERIOD_MS);
        Some(Self {
            quota_us: i64::from(millicores) * i64::from(period_ms),
            period_us: i64::from(period_ms) * 1000,
        })
    }

    /// CFS can grant a full quota at either edge of a sample. Bound the
    /// interval by the signed timeout before applying this check.
    pub fn plausible(cpu_us: i64, millicores: u32, elapsed_us: i64) -> bool {
        let Some(limit) = Self::for_millicores(millicores) else {
            return false;
        };
        cpu_us >= 0
            && elapsed_us >= 0
            && i128::from(cpu_us) * 1000
                <= (i128::from(elapsed_us) + 2 * i128::from(limit.period_us))
                    * i128::from(millicores)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_all_supported_shares() {
        assert!(CpuBandwidth::for_millicores(0).is_none());
        for millicores in 1..=256_000 {
            let limit = CpuBandwidth::for_millicores(millicores).unwrap();
            assert!(limit.quota_us >= 1000);
            assert!((100_000..=1_000_000).contains(&limit.period_us));
            assert_eq!(
                limit.quota_us * 1000,
                i64::from(millicores) * limit.period_us
            );
            if millicores >= 10 {
                assert_eq!(limit.period_us, 100_000);
            }
        }
    }

    #[test]
    fn bounds_include_two_quota_periods_and_no_extra_microsecond() {
        for (millis, maximum) in [(1, 3000), (9, 11_016), (10, 12_000), (500, 600_000)] {
            assert!(CpuBandwidth::plausible(maximum, millis, 1_000_000));
            assert!(!CpuBandwidth::plausible(maximum + 1, millis, 1_000_000));
        }
        assert!(!CpuBandwidth::plausible(0, 0, 1));
        assert!(!CpuBandwidth::plausible(0, 1, -1));
        assert!(!CpuBandwidth::plausible(-1, 1, 1));
        assert!(!CpuBandwidth::plausible(i64::MAX, 1, i64::MAX));
    }
}
