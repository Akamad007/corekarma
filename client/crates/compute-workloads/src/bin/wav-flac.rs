fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    anyhow::ensure!(args.len() == 1, "expected one fixed codec profile");
    let profile = args[0].parse()?;
    compute_workloads::run(|input| compute_workloads::media::flac(input, profile))
}
