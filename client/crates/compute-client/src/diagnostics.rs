//! Operational events only. Keep payloads, keys and free-form errors out of traces.
use anyhow::Result;
use clap::Parser;
use std::future::Future;
use tracing_subscriber::{
    EnvFilter,
    filter::{LevelFilter, filter_fn},
    prelude::*,
};

const CLIENT_TARGETS: &[&str] = &["compute_agent", "compute_cli", "compute_client"];

fn client_target(target: &str) -> bool {
    CLIENT_TARGETS.contains(&target.split("::").next().unwrap_or_default())
}

/// Both binaries reserve stdout for command results and MCP frames. Even a global
/// RUST_LOG=trace must not turn on third-party HTTP, DNS or transport diagnostics.
pub async fn run<T: Parser, F: Future<Output = Result<()>>>(
    execute: impl FnOnce(T) -> F,
) -> Result<()> {
    tracing_subscriber::registry()
        .with(
            EnvFilter::builder()
                .with_default_directive(LevelFilter::INFO.into())
                .from_env_lossy(),
        )
        .with(
            tracing_subscriber::fmt::layer()
                .with_writer(std::io::stderr)
                .with_ansi(false)
                .with_filter(filter_fn(|metadata| client_target(metadata.target()))),
        )
        .init();

    // Clap supplies a canonical subcommand name. Never record argv or options.
    let mut matches = T::command().get_matches();
    let command = matches.subcommand_name().unwrap_or_default().to_owned();
    let parsed = T::from_arg_matches_mut(&mut matches).unwrap_or_else(|e| e.exit());
    tracing::debug!(%command, "command started");
    let result = execute(parsed).await;
    match &result {
        Ok(()) => tracing::debug!(%command, "command completed"),
        Err(error) => {
            let reason = failure(error);
            tracing::debug!(%command, reason, "command failed");
            if matches!(command.as_str(), "mcp" | "desktop-mcp") {
                anyhow::bail!("MCP session failed ({reason})");
            }
        }
    }
    result
}

/// Do not inspect error text, even for errors constructed by the coordinator.
pub fn failure(error: &anyhow::Error) -> &'static str {
    if let Some(issue) = error.downcast_ref::<crate::container_ui::SetupIssue>() {
        return issue.code;
    }
    if error.is::<crate::peer::CacheLimit>() {
        return "cache_full";
    }
    if crate::net::disk_capacity_exhausted(error) {
        return "storage_full";
    }
    if let Some(status) = crate::net::http_status(error) {
        return match status.as_u16() {
            401 | 403 => "access_denied",
            409 => "conflict",
            429 => "rate_limit",
            500..=599 => "server",
            _ => "request_rejected",
        };
    }
    if let Some(http) = error.downcast_ref::<reqwest::Error>() {
        return if http.is_timeout() {
            "timeout"
        } else if http.is_connect() {
            "connect"
        } else {
            "transport"
        };
    }
    if error.is::<tokio::time::error::Elapsed>() {
        "timeout"
    } else if error.is::<std::io::Error>() {
        "io"
    } else if error.is::<serde_json::Error>() {
        "json"
    } else {
        "other"
    }
}

/// Count one background operation, independently of its retry policy. Emit
/// warnings at 1, 2, 4, ... failures and one recovery event after success.
#[derive(Default)]
pub struct RetryLog {
    consecutive: u32,
}

impl RetryLog {
    pub fn observe<T>(&mut self, operation: &'static str, result: &Result<T>) {
        match result {
            Ok(_) if self.consecutive > 0 => {
                let failures = std::mem::take(&mut self.consecutive);
                tracing::info!(operation, failures, "operation recovered");
            }
            Ok(_) => {}
            Err(error) => {
                self.consecutive = self.consecutive.saturating_add(1);
                if self.consecutive.is_power_of_two() {
                    tracing::warn!(
                        operation,
                        failures = self.consecutive,
                        reason = failure(error),
                        "operation deferred"
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_counter_resets_on_recovery_and_never_wraps() {
        let mut log = RetryLog::default();
        let failed: Result<()> = Err(anyhow::anyhow!("private"));
        for failures in 1..=3 {
            log.observe("poll", &failed);
            assert_eq!(log.consecutive, failures);
        }
        log.consecutive = u32::MAX;
        log.observe("poll", &failed);
        assert_eq!(log.consecutive, u32::MAX);
        log.observe("poll", &Ok(()));
        assert_eq!(log.consecutive, 0);
    }

    #[test]
    fn filters_transport_targets_and_never_formats_errors() {
        for name in [
            "compute_agent",
            "compute_cli",
            "compute_client::net::rotation",
        ] {
            assert!(client_target(name));
        }
        for name in ["reqwest", "compute_client_extra", "iroh::endpoint", "log"] {
            assert!(!client_target(name));
        }
        let private = "https://invalid.example/private?key=redaction-test";
        assert_eq!(failure(&anyhow::anyhow!(private)), "other");
        let error = std::io::Error::other(private);
        assert_eq!(failure(&anyhow::Error::new(error).context(private)), "io");
    }
}
