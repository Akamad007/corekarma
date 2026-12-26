//! No GPU required. Every case fails before the Python child starts.
use anyhow::Result;
use std::{
    io::Write,
    process::{Command, Stdio},
};

const VECTOR: &str = env!("CARGO_BIN_EXE_vector-add");
const EMBEDDINGS: &str = env!("CARGO_BIN_EXE_embeddings");

#[test]
fn gpu_entrypoints_never_emit_plaintext_or_accept_overrides() -> Result<()> {
    #[expect(deprecated, reason = "match v1 recipient keys")]
    let recipient = age::x25519::Identity::generate().to_public().to_string();
    for (program, args, input, message) in [
        (
            VECTOR,
            &["1", "0"][..],
            &b"[true,1]"[..],
            "invalid vector offsets",
        ),
        (VECTOR, &["1", "0"], b"[1,2]", "missing assigned GPU"),
        (VECTOR, &["1", "0", "other"], b"", "expected vector length"),
        (
            EMBEDDINGS,
            &["64", "other"],
            b"",
            "expected embedding token limit",
        ),
        (EMBEDDINGS, &["0"], b"", "invalid token limit"),
        (EMBEDDINGS, &["64"], b"\xff", "expected UTF-8"),
        (EMBEDDINGS, &["64"], &[b'x'; 32769], "input limit"),
    ] {
        let mut child = Command::new(program)
            .env_clear()
            .env("POOL_RESULT_RECIPIENT", &recipient)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        child.stdin.take().unwrap().write_all(input)?;
        let result = child.wait_with_output()?;
        assert!(!result.status.success());
        assert!(result.stdout.is_empty());
        let stderr = String::from_utf8(result.stderr)?;
        assert!(stderr.contains(message), "expected {message}");
        assert!(!stderr.contains(&recipient));
    }
    Ok(())
}
