use anyhow::Result;
use serde_json::{Value, json};
use std::process::Command;

#[test]
fn desktop_setup_rejects_an_invalid_origin_before_discovery() -> Result<()> {
    use std::{io::Write, process::Stdio};
    let mut child = Command::new(env!("CARGO_BIN_EXE_compute-cli"))
        .env("RUST_LOG", "debug")
        .arg("desktop-mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let token = "abcd".repeat(16);
    let settings = json!({"token":token,"url":"http://private-origin.invalid","ca":"private-ca"});
    writeln!(child.stdin.take().unwrap(), "{settings}")?;
    let output = child.wait_with_output()?;
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let logs = String::from_utf8(output.stderr)?;
    assert_eq!(
        logs.lines().last(),
        Some("Error: MCP session failed (desktop_url)")
    );
    assert!(!logs.contains(&token) && !logs.contains("private-"));
    Ok(())
}

#[test]
fn cli_debug_preserves_json_stdout() -> Result<()> {
    let output = Command::new(env!("CARGO_BIN_EXE_compute-cli"))
        .env("RUST_LOG", "debug")
        .args(["validate", "../../examples/cpu.json"])
        .output()?;
    assert!(output.status.success());
    assert_eq!(
        serde_json::from_slice::<Value>(&output.stdout)?,
        json!({"valid": true})
    );
    let logs = String::from_utf8(output.stderr)?;
    assert!(logs.contains("command=validate") && logs.contains("command completed"));
    assert!(!logs.contains("cpu.json"));
    Ok(())
}

#[cfg(feature = "provider")]
#[test]
fn mcp_logs_use_only_known_names_and_preserve_protocol_frames() -> Result<()> {
    use std::{io::Write, process::Stdio};
    let dir = tempfile::tempdir()?;
    let mut child = Command::new(env!("CARGO_BIN_EXE_compute-agent"))
        .env("RUST_LOG", "trace")
        .arg("mcp")
        .arg(dir.path().join("private-socket"))
        .arg("--read-only")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut input = child.stdin.take().unwrap();
    for request in [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize",
            "params":{"protocolVersion":"2025-11-25"}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call",
            "params":{"name":"private-tool-name"}}),
        json!({"jsonrpc":"2.0","id":"private-request","method":"tools/call",
            "params":{"name":"pool_machine_status","arguments":{"private-arg":"private-value"}}}),
    ] {
        writeln!(input, "{request}")?;
    }
    drop(input);
    let output = child.wait_with_output()?;
    assert!(output.status.success());
    let frames = String::from_utf8(output.stdout)?
        .lines()
        .map(serde_json::from_str)
        .collect::<serde_json::Result<Vec<Value>>>()?;
    assert_eq!(frames.len(), 3);
    assert_eq!(frames[1]["error"]["code"], -32602);
    assert_eq!(frames[2]["id"], "private-request");
    assert_eq!(frames[2]["result"]["isError"], true);
    let logs = String::from_utf8(output.stderr)?;
    assert!(logs.contains("MCP session opened"));
    assert!(logs.contains("tool=\"pool_machine_status\"") && logs.contains("ok=false"));
    assert!(!logs.contains("private-"));
    Ok(())
}
