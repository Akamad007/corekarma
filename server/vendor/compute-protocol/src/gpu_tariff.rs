use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum NvidiaBoard {
    #[serde(rename = "rtx-4070-ti-12gb")]
    Rtx4070Ti,
    #[serde(rename = "rtx-5070-ti-16gb")]
    Rtx5070Ti,
}

#[derive(Debug, Serialize)]
pub struct BoardSpec {
    pub model: &'static str,
    pub cuda_cores: u32,
    pub reference_boost_mhz: u32,
    pub vram_gib: u32,
}

impl NvidiaBoard {
    pub fn spec(self) -> BoardSpec {
        match self {
            Self::Rtx4070Ti => BoardSpec {
                model: "NVIDIA GeForce RTX 4070 Ti",
                cuda_cores: 7680,
                reference_boost_mhz: 2610,
                vram_gib: 12,
            },
            Self::Rtx5070Ti => BoardSpec {
                model: "NVIDIA GeForce RTX 5070 Ti",
                cuda_cores: 8960,
                reference_boost_mhz: 2450,
                vram_gib: 16,
            },
        }
    }
}

impl BoardSpec {
    /// Rounded reference TFLOP/s at two FP32 operations per CUDA core per cycle.
    pub fn fp32_weight(&self) -> u32 {
        (2 * self.cuda_cores * self.reference_boost_mhz + 500_000) / 1_000_000
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GpuBoardTariff {
    pub board: NvidiaBoard,
    /// Micro-units of the selected asset per reference TFLOP/s per active second.
    pub compute_unit_rate: u32,
    /// Micro-units per nominal installed GiB per active second.
    pub vram_gib_rate: u32,
}

impl GpuBoardTariff {
    pub fn prices_compute_and_memory(self) -> bool {
        self.compute_unit_rate > 0 && self.vram_gib_rate > 0
    }

    pub fn compute_rate(self) -> i64 {
        i64::from(self.board.spec().fp32_weight()) * i64::from(self.compute_unit_rate)
    }

    pub fn memory_rate(self) -> i64 {
        i64::from(self.board.spec().vram_gib) * i64::from(self.vram_gib_rate)
    }

    pub fn active_second_rate(self) -> i64 {
        self.compute_rate() + self.memory_rate()
    }

    pub fn breakdown(self) -> serde_json::Value {
        let spec = self.board.spec();
        serde_json::json!({
            "tariff": self, "reference_board": spec, "reference_fp32_tflops": spec.fp32_weight(),
            "compute_rate_per_active_second": self.compute_rate(),
            "vram_rate_per_active_second": self.memory_rate(),
            "gpu_rate": self.active_second_rate(), "meter": "cpu+gpu-active-v2",
            "allocation_rate": 0, "dispatch_qualified": false
        })
    }
}
