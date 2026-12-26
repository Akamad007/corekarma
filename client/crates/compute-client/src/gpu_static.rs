use anyhow::{Result, bail};
use compute_protocol::capacity::DetectedGpu;
use serde_json::Value;
use std::collections::BTreeSet;

#[path = "gpu_unavailable.rs"]
mod execution;
pub(crate) use execution::{Reservation, ready};

const UNAVAILABLE: &str = "GPU inventory is unavailable in the static CPU-only kit. Use a native GNU/Linux supervisor for NVIDIA inventory.";

pub fn inspect() -> Result<Value> {
    bail!(UNAVAILABLE);
}

pub(crate) fn selected_inventory(selected: &BTreeSet<String>) -> Result<Vec<DetectedGpu>> {
    if !selected.is_empty() {
        bail!(UNAVAILABLE);
    }
    Ok(Vec::new())
}
