use anyhow::{Result, ensure};
use compute_protocol::domain::{MAX_BLOB, result_recipient_ok};
use std::io::{Read, Write};
pub fn run(transform: impl FnOnce(&[u8]) -> Result<Vec<u8>>) -> Result<()> {
    run_bounded(MAX_BLOB, transform)
}

fn run_bounded(limit: usize, transform: impl FnOnce(&[u8]) -> Result<Vec<u8>>) -> Result<()> {
    let recipient = std::env::var("POOL_RESULT_RECIPIENT")?;
    ensure!(
        result_recipient_ok(&recipient),
        "invalid consumer recipient"
    );
    #[expect(deprecated, reason = "Compute Pool v1 peers use X25519 recipient keys")]
    let key: age::x25519::Recipient = recipient
        .parse()
        .map_err(|_| anyhow::anyhow!("invalid consumer recipient"))?;
    let mut input = Vec::new();
    std::io::stdin()
        .take(limit as u64 + 1)
        .read_to_end(&mut input)?;
    ensure!(input.len() <= limit, "input limit");
    let output = transform(&input)?;
    let ciphertext = age::encrypt(&key, &output)?;
    ensure!(ciphertext.len() <= MAX_BLOB, "output limit");
    std::io::stdout().write_all(&ciphertext)?;
    Ok(())
}

pub mod gpu;
pub mod media;
