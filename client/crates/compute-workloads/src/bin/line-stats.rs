fn main() -> anyhow::Result<()> {
    compute_workloads::run(compute_protocol::domain::line_stats)
}
