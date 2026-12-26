use anyhow::Result;
use compute_protocol::gpu_tariff::NvidiaBoard;
use nvml_wrapper::Nvml;
use serde_json::{Value, json};

#[cfg_attr(target_os = "linux", path = "gpu_nvidia.rs")]
#[cfg_attr(not(target_os = "linux"), path = "gpu_unavailable.rs")]
mod execution;
pub(crate) use execution::{Reservation, ready};

/// Inventory is informational until an exact nvproxy/device/meter combination qualifies.
pub fn inspect() -> Result<Value> {
    let nv = Nvml::init()?;
    let driver = nv.sys_driver_version()?;
    let cuda = nv.sys_cuda_driver_version()?;
    let (devices, unavailable) = inventory(nv.device_count()?, |i| {
        let d = nv.device_by_index(i)?;
        let mem = d.memory_info()?;
        let cap = d.cuda_compute_capability().ok();
        let activity = d.utilization_rates().ok();
        let model = d.name()?;
        let board = [NvidiaBoard::Rtx4070Ti, NvidiaBoard::Rtx5070Ti]
            .into_iter()
            .find(|board| board.spec().model == model);
        let uuid = d.uuid()?;
        Ok(json!({
            "kind": device_kind(&d, &uuid),
            "uuid": uuid, "model": model,
            "cuda_cores": d.num_cores().ok(),
            "vram_bytes": mem.total, "free_vram_bytes": mem.free,
            "reference_pricing_board": board,
            "compute_capability": cap.map(|v| (v.major, v.minor)),
            "compute_processes": d.running_compute_processes().ok().map(|p| p.len()),
            "graphics_processes": d.running_graphics_processes().ok().map(|p| p.len()),
            "display_active": d.is_display_active().ok(),
            "display_connected": d.is_display_connected().ok(),
            "exclusive_process": d.compute_mode().ok().map(|mode|
                matches!(mode, nvml_wrapper::enum_wrappers::device::ComputeMode::ExclusiveProcess)),
            "utilization_percent": activity.map(|u| u.gpu), "active_billing_qualified": false
        }))
    });
    Ok(
        json!({"driver":driver,"cuda_driver_api_version":cuda,"devices":devices,
        "unavailable_indices":unavailable}),
    )
}

// An unreadable PCI device must not hide healthy siblings. Indices are
// diagnostics only. Admission always rechecks the selected physical UUID.
fn inventory(count: u32, read: impl Fn(u32) -> Result<Value>) -> (Vec<Value>, Vec<u32>) {
    let mut devices = Vec::new();
    let mut unavailable = Vec::new();
    for index in 0..count {
        match read(index) {
            Ok(device) => devices.push(device),
            Err(_) => {
                tracing::warn!(index, "NVIDIA device unavailable during inventory");
                unavailable.push(index);
            }
        }
    }
    (devices, unavailable)
}

/// Collect only selected devices. Full-GPU UUIDs and MIG UUIDs stay distinct.
pub(crate) fn selected_inventory(
    selected: &std::collections::BTreeSet<String>,
) -> anyhow::Result<Vec<compute_protocol::capacity::DetectedGpu>> {
    if selected.is_empty() {
        return Ok(Vec::new());
    }
    let nvml = Nvml::init()?;
    let mut devices = Vec::new();
    for uuid in selected {
        match nvml.device_by_uuid(uuid.as_str()) {
            Ok(device) => {
                anyhow::ensure!(device.uuid()? == *uuid, "selected GPU identity mismatch");
                devices.push(compute_protocol::capacity::DetectedGpu {
                    uuid: uuid.clone(),
                    model: device.name()?,
                    vram_bytes: device.memory_info()?.total,
                    kind: device_kind(&device, uuid),
                });
            }
            Err(nvml_wrapper::error::NvmlError::NotFound) => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(devices)
}

fn device_kind(
    device: &nvml_wrapper::Device<'_>,
    uuid: &str,
) -> compute_protocol::capacity::GpuKind {
    use compute_protocol::capacity::GpuKind;
    if uuid.starts_with("MIG-") {
        return GpuKind::Partitioned;
    }
    physical_device_kind(device)
}

// NVML exposes virtualization mode through this library on Linux only.
#[cfg(not(target_os = "linux"))]
fn physical_device_kind(_: &nvml_wrapper::Device<'_>) -> compute_protocol::capacity::GpuKind {
    compute_protocol::capacity::GpuKind::Unknown
}

#[cfg(target_os = "linux")]
fn physical_device_kind(device: &nvml_wrapper::Device<'_>) -> compute_protocol::capacity::GpuKind {
    use compute_protocol::capacity::GpuKind;
    use nvml_wrapper::{enum_wrappers::device::GpuVirtualizationMode as Mode, error::NvmlError};
    match device.virtualization_mode() {
        Ok(Mode::Bare | Mode::PassThrough) => {}
        Ok(_) => return GpuKind::Virtual,
        Err(_) => return GpuKind::Unknown,
    }
    match device.mig_mode() {
        Ok(mode) if mode.current == 0 && mode.pending == 0 => GpuKind::Whole,
        Ok(_) => GpuKind::Partitioned,
        Err(NvmlError::NotSupported) => GpuKind::Whole,
        Err(_) => GpuKind::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn broken_adapter_does_not_hide_a_healthy_sibling() {
        let (devices, unavailable) = inventory(3, |i| {
            anyhow::ensure!(i == 1, "device unavailable");
            Ok(json!({"index":i}))
        });
        assert_eq!(unavailable, [0, 2]);
        assert_eq!(devices, [json!({"index":1})]);
    }
}
