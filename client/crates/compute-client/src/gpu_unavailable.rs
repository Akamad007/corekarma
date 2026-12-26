use anyhow::{Result, bail};
use compute_protocol::wire::GpuReading;
use std::path::Path;

const UNSUPPORTED: &str = "GPU execution requires the native GNU/Linux NVML supervisor";

pub(crate) fn ready(_: &str, _: bool) -> Result<(String, u32)> {
    bail!(UNSUPPORTED)
}

pub(crate) enum Reservation {}

impl Reservation {
    pub(crate) fn acquire(_: &str, _: &str, _: bool, _: u32) -> Result<Self> {
        bail!(UNSUPPORTED)
    }

    pub(crate) fn usable_mib(&self) -> Result<u32> {
        match *self {}
    }
    pub(crate) async fn monitor<T>(
        &mut self,
        _: &Path,
        _: impl Future<Output = Result<T>>,
    ) -> Result<(T, GpuReading)> {
        match *self {}
    }

    pub(crate) fn finish(&mut self) -> Result<()> {
        match *self {}
    }
}
