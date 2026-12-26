//! Fixed CUDA image entrypoints and independent checks for decrypted results.
use anyhow::{Context, Result, ensure};
use std::{
    io::{Read, Write},
    process::{Command, Stdio},
};

/// Reserved by reviewed GPU child processes for a typed CUDA allocation error.
pub const CUDA_OOM_EXIT: i32 = 86;

const MAX_INPUT: usize = 32 * 1024;
const MAX_OUTPUT: usize = 16 * 1024;
const MODEL: &str = "all-MiniLM-L6-v2";
const REVISION: &str = "1110a243fdf4706b3f48f1d95db1a4f5529b4d41";

fn offsets(input: &[u8]) -> Result<[i64; 2]> {
    ensure!(input.len() <= MAX_INPUT, "vector input too large");
    let pair: [i64; 2] =
        serde_json::from_slice(input).map_err(|_| anyhow::anyhow!("invalid vector offsets"))?;
    ensure!(
        pair.iter().all(|x| x.unsigned_abs() <= 65535),
        "vector offset out of range"
    );
    Ok(pair)
}

/// The checksum is an exact result check, not evidence of which hardware ran it.
pub fn verify_vector(input: &[u8], elements: u32, seed: u32, output: &[u8]) -> Result<()> {
    ensure!((1..=1_048_576).contains(&elements), "invalid vector length");
    let [a, b] = offsets(input)?;
    // The largest possible product fits comfortably into a signed 64-bit integer.
    let n = i64::from(elements);
    let sum = n * (n - 1 + a + b + i64::from(seed));
    let expected = format!(r#"{{"elements":{n},"sum":{sum},"device":"cuda"}}"#);
    ensure!(output == expected.as_bytes(), "vector checksum mismatch");
    Ok(())
}

/// Structural validation only. A unit norm does not establish inference correctness.
pub fn verify_embedding(output: &[u8]) -> Result<()> {
    ensure!(output.len() <= MAX_OUTPUT, "embedding too large");
    let result: serde_json::Value =
        serde_json::from_slice(output).map_err(|_| anyhow::anyhow!("invalid embedding"))?;
    ensure!(
        result.as_object().is_some_and(|obj| obj.len() == 3)
            && result["model"] == MODEL
            && result["revision"] == REVISION,
        "unexpected embedding model"
    );
    let values = result["embedding"]
        .as_array()
        .context("missing embedding")?;
    ensure!(values.len() == 384, "unexpected embedding dimensions");
    let mut norm = 0.0;
    for value in values {
        let x = value.as_f64().context("invalid embedding coordinate")?;
        norm += x * x;
    }
    ensure!((norm - 1.0).abs() < 0.001, "invalid embedding norm");
    Ok(())
}

pub fn run_vector() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    ensure!(args.len() == 2, "expected vector length and seed");
    let elements: u32 = args[0].parse()?;
    let seed: u32 = args[1].parse()?;
    ensure!((1..=1_048_576).contains(&elements), "invalid vector length");
    crate::run_bounded(MAX_INPUT, |input| {
        let [left, right] = offsets(input)?;
        let mut command = gpu_command("/opt/corekarma/vector-cuda")?;
        command.arg(elements.to_string()).arg(seed.to_string());
        // Keep customer values off the command line. An explicit byte order
        // gives the native runner a fixed-size input, independent of JSON.
        let mut binary_offsets = [0; 16];
        binary_offsets[..8].copy_from_slice(&left.to_le_bytes());
        binary_offsets[8..].copy_from_slice(&right.to_le_bytes());
        let output = invoke(command, &binary_offsets)?;
        verify_vector(input, elements, seed, &output)?;
        Ok(output)
    })
}

pub fn run_embeddings() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    ensure!(args.len() == 1, "expected embedding token limit");
    let tokens: u16 = args[0].parse()?;
    ensure!((1..=256).contains(&tokens), "invalid token limit");
    crate::run_bounded(MAX_INPUT, |input| {
        ensure!(std::str::from_utf8(input).is_ok(), "expected UTF-8");
        let mut command = interpreter()?;
        command.arg("embeddings").arg(tokens.to_string());
        let output = invoke(command, input)?;
        verify_embedding(&output)?;
        Ok(output)
    })
}

fn interpreter() -> Result<Command> {
    let mut command = gpu_command("/opt/corekarma/python")?;
    command
        .env("HF_HUB_OFFLINE", "1")
        .env("TOKENIZERS_PARALLELISM", "false")
        .env("OMP_NUM_THREADS", "1")
        .env("MKL_NUM_THREADS", "1")
        .env("CUDA_CACHE_DISABLE", "1")
        .args(["-I", "-B", "/opt/corekarma/program.py"]);
    Ok(command)
}

fn gpu_command(path: &str) -> Result<Command> {
    let uuid = std::env::var("POOL_GPU_UUID").context("missing assigned GPU")?;
    let mut command = Command::new(path);
    command
        .env_clear()
        .env("POOL_GPU_UUID", uuid)
        .env("HOME", "/tmp")
        .env(
            "LD_LIBRARY_PATH",
            "/usr/local/nvidia/lib64:/usr/local/nvidia/lib",
        );
    Ok(command)
}

// The sandbox supervisor enforces the lease and kills the complete cgroup.
// Keep both pipes private, limit plaintext and reap the worker on all paths.
fn invoke(mut command: Command, input: &[u8]) -> Result<Vec<u8>> {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let result = (|| {
        child
            .stdin
            .take()
            .context("missing input")?
            .write_all(input)?;
        let mut output = Vec::new();
        child
            .stdout
            .take()
            .context("missing output")?
            .take(MAX_OUTPUT as u64 + 1)
            .read_to_end(&mut output)?;
        ensure!(output.len() <= MAX_OUTPUT, "invalid GPU output size");
        Ok(output)
    })();
    if result.is_err() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    let output = result?;
    if status.code() == Some(CUDA_OOM_EXIT) && output.is_empty() {
        std::process::exit(CUDA_OOM_EXIT);
    }
    ensure!(
        status.success() && !output.is_empty(),
        "fixed CUDA workload failed"
    );
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verifies_exact_sum_and_rejects_substitution() {
        let result = br#"{"elements":3,"sum":9,"device":"cuda"}"#;
        assert!(verify_vector(b"[-7,5]", 3, 3, result).is_ok());
        assert!(verify_vector(b"[-7,5]", 3, 2, result).is_err());
        assert!(verify_vector(b"[-7,6]", 3, 3, result).is_err());
        assert!(verify_vector(b"[-7,5]", 3, 3, b"{}").is_err());
        assert!(verify_vector(b"[-7,5]", 0, 3, result).is_err());
        assert!(verify_vector(b"[true,1]", 3, 3, result).is_err());
        assert!(verify_vector(b"[65536,-65535]", 3, 0, result).is_err());
        assert!(verify_vector(b"[-7,5,1]", 3, 3, result).is_err());
    }

    #[test]
    fn checks_pinned_embedding_shape_and_norm() {
        let encode = |revision: &str, vector: &[f64]| {
            serde_json::to_vec(&serde_json::json!({
                "model": MODEL, "revision": revision, "embedding": vector,
            }))
            .unwrap()
        };
        let mut vector = [0.0; 384];
        assert!(verify_embedding(&encode(REVISION, &vector)).is_err());
        vector[0] = 1.0;
        assert!(verify_embedding(&encode(REVISION, &vector)).is_ok());
        assert!(verify_embedding(&encode("other", &vector)).is_err());
        assert!(verify_embedding(&encode(REVISION, &vector[1..])).is_err());
    }
}
