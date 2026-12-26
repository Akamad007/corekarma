//! Disposable sandbox fixture. Keeps real text processing alive long enough
//! to confirm two simultaneous sandboxes and interrupt an in-flight attempt.

fn main() -> anyhow::Result<()> {
    compute_workloads::run(|input| {
        std::thread::sleep(std::time::Duration::from_secs(30));
        compute_protocol::domain::line_stats(input)
    })
}
