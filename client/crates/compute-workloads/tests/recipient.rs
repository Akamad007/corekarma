use anyhow::Result;
use std::io::Write;
use std::process::{Command, Stdio};

#[test]
fn workload_encrypts_for_the_registered_recipient() -> Result<()> {
    #[expect(
        deprecated,
        reason = "exercise the X25519 recipient format used by v1 peers"
    )]
    let identity = age::x25519::Identity::generate();
    let mut program = Command::new(env!("CARGO_BIN_EXE_line-stats"))
        .env("POOL_RESULT_RECIPIENT", identity.to_public().to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let input = b"one two\nthree\n";
    program.stdin.take().unwrap().write_all(input)?;
    let result = program.wait_with_output()?;
    assert!(result.status.success());
    let expected = compute_protocol::domain::line_stats(input)?;
    assert_eq!(age::decrypt(&identity, &result.stdout)?, expected);
    Ok(())
}

#[test]
fn invalid_recipient_exits_without_output() -> Result<()> {
    let result = Command::new(env!("CARGO_BIN_EXE_line-stats"))
        .env("POOL_RESULT_RECIPIENT", "invalid-checksum")
        .stdin(Stdio::null())
        .output()?;
    assert!(!result.status.success());
    assert!(result.stdout.is_empty());
    Ok(())
}
