use tracing_subscriber::EnvFilter;

fn log_filter(value: &str) -> EnvFilter {
    // Only reviewed coordinator events. Dependency debug logs can include URLs,
    // SQL statements, user-supplied parameters and transport internals.
    let level = value.strip_prefix("compute_server=").unwrap_or(value);
    let level = match level {
        "off" | "error" | "warn" | "info" | "debug" | "trace" => level,
        _ => "info",
    };
    EnvFilter::new(format!("compute_server={level}"))
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    tracing_subscriber::fmt()
        .with_env_filter(log_filter(&std::env::var("RUST_LOG").unwrap_or_default()))
        .with_ansi(false)
        .with_writer(std::io::stderr)
        .init();
    compute_server::control::run().await
}

#[test]
fn logging_never_enables_dependency_targets() {
    for (requested, expected) in [
        ("", "info"),
        ("debug", "debug"),
        ("compute_server=warn", "warn"),
        ("compute_server=info,sqlx=trace", "info"),
        ("reqwest=debug", "info"),
    ] {
        let subscriber = tracing_subscriber::fmt()
            .with_env_filter(log_filter(requested))
            .finish();
        tracing::subscriber::with_default(subscriber, || {
            assert!(!tracing::enabled!(target: "reqwest", tracing::Level::ERROR));
            assert!(!tracing::enabled!(target: "sqlx", tracing::Level::ERROR));
            assert_eq!(tracing::enabled!(tracing::Level::INFO), expected != "warn");
            assert_eq!(
                tracing::enabled!(tracing::Level::DEBUG),
                expected == "debug"
            );
        });
    }
}
