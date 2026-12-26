mod batch_journal;
#[cfg(feature = "provider")]
mod capacity;
pub mod consumer;
pub mod container_ui;
pub mod diagnostics;
#[cfg(feature = "provider")]
pub mod enrollment;
#[cfg(feature = "provider")]
#[cfg_attr(target_env = "musl", path = "gpu_static.rs")]
pub mod gpu;
mod local_journal;
#[cfg(all(feature = "provider", target_os = "linux"))]
pub mod machine;
mod native_provider;
pub mod net;
pub mod peer;
#[cfg(all(feature = "provider", target_os = "linux"))]
pub mod provider_setup;
#[cfg(feature = "provider")]
pub mod runtime;
mod submission_recovery;
#[cfg(feature = "provider")]
pub mod supervisor;
pub mod ui;

pub mod evidence;

pub mod peer_budget;
mod peer_routes;
mod pickup;
mod private_lan;
mod relay_dns;
pub mod result_archive;
mod saved_result;

pub mod mcp;
mod strict_json;
pub mod submission;
