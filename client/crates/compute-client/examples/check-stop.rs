//! Benign cancellation qualification for the disposable recovery guest.
use anyhow::{Result, ensure};
use compute_client::{
    net,
    supervisor::{Op, request},
};
use compute_protocol::{
    clock::UtcInstant,
    crypto::{Envelope, sign, signing, verify, verifying},
    domain::Manifest,
    wire::TerminationRecord,
};
use std::{fs, path::PathBuf};
use uuid::Uuid;

#[tokio::main]
async fn main() -> Result<()> {
    ensure!(
        std::env::var("COMPUTE_POOL_DISPOSABLE").as_deref() == Ok("yes"),
        "disposable guest only"
    );
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    ensure!(
        args.len() == 3,
        "check-stop STATE JOURNALED_MANIFEST INDEPENDENT_UUID"
    );
    let state = PathBuf::from(&args[0]);
    let socket = state.join("ipc.sock");
    let mut m: Manifest = net::load(&PathBuf::from(&args[1]))?;
    m.attempt = Uuid::parse_str(args[2].to_str().unwrap_or_default())?;
    m.issued = UtcInstant::now();
    m.launch_by = m.issued + time::Duration::seconds(25);
    m.expires = m.issued + time::Duration::seconds(90);
    let dir = state.join("attempts").join(m.attempt.to_string());
    if dir.join("terminated").is_file() {
        m = net::load(&dir.join("manifest"))?;
    }
    let key = signing(&fs::read_to_string(state.join("dispatch.key"))?)?;
    let public = verifying(&fs::read_to_string(state.join("supervisor.pub"))?)?;
    let mut oversized = m.clone();
    oversized.attempt = Uuid::new_v4();
    oversized.template.license = "x".repeat(20 * 1024);
    let stop = sign(&key, "stop-attempt-v1", &oversized)?;
    ensure!(
        request::<Envelope>(&socket, Op::Abort { grant: stop })
            .await
            .is_err(),
        "oversize cancellation accepted"
    );
    ensure!(
        !state
            .join("attempts")
            .join(oversized.attempt.to_string())
            .exists(),
        "oversize cancellation journaled"
    );
    let mut other = m.clone();
    other.node = Uuid::new_v4();
    ensure!(
        request::<Envelope>(
            &socket,
            Op::Abort {
                grant: sign(&key, "stop-attempt-v1", &other)?
            }
        )
        .await
        .is_err(),
        "foreign node accepted"
    );
    for _ in 0..2 {
        let proof: Envelope = request(
            &socket,
            Op::Abort {
                grant: sign(&key, "stop-attempt-v1", &m)?,
            },
        )
        .await?;
        let r: TerminationRecord = verify(&public, "supervisor-terminated-v1", &proof)?;
        ensure!(
            r == TerminationRecord::for_manifest(&m)?,
            "different attempt confirmed"
        );
    }
    ensure!(
        net::load::<Manifest>(&dir.join("manifest"))? == m && dir.join("terminated").is_file(),
        "prelaunch cancellation was not durable"
    );
    Ok(())
}
