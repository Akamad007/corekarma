//! Two independent Linux processes. Only permits, receipts and hashes use the
//! fixture directory. The actual encrypted bytes must cross the QUIC socket.
use anyhow::{Context, Result, ensure};
use compute_client::{
    net,
    peer::{self, Peer},
};
use compute_protocol::{
    clock::UtcInstant,
    crypto::{generate_signing_key, sign, verify, verifying},
    domain::{MAX_BLOB, digest},
    peer::{Content, Permit, RESULT_CHUNK_BYTES, SourceReport, Ticket, TransferProof},
};
use rand::RngCore;
use serde::{Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    time::{Duration, Instant},
};
use tokio::{
    process::Command,
    time::{sleep, timeout},
};
use uuid::Uuid;

const LOOPBACK_BYTES: usize = 1 << 30;
const SMOKE_BYTES: usize = 32 << 20;

#[path = "peer_soak/lan.rs"]
mod lan;
// Leave room for the age header and authentication tags inside each permit.
const PAYLOAD: usize = MAX_BLOB - 4096;

const INTERRUPTED: i32 = 73;
const FIRST_PREFIX: usize = RESULT_CHUNK_BYTES * 16;
const PERMIT_LIFETIME: time::Duration = time::Duration::seconds(40);

// SSH wrappers can inherit a different umask from the local driver.
fn private_temp() -> tempfile::Builder<'static, 'static> {
    let mut builder = tempfile::Builder::new();
    builder.permissions(fs::Permissions::from_mode(0o700));
    builder
}

fn check_admission(dir: &Path, permit: &Permit, key: &ed25519_dalek::VerifyingKey) -> Result<()> {
    let report: SourceReport = net::load(
        &dir.join("transfer-admissions")
            .join(permit.transfer.to_string()),
    )?;
    ensure!(verify::<Permit>(key, "peer-read", &report.permit)? == *permit);
    let source = verifying(&permit.source)?;
    ensure!(verify::<Permit>(&source, "peer-admitted", &report.source)? == *permit);
    Ok(())
}

fn publish(root: &Path, name: &str, record: &impl Serialize) -> Result<()> {
    if lan::enabled() {
        return lan::send(name, record);
    }
    let pending = root.join(format!("{name}.pending"));
    net::private(&pending, serde_json::to_vec(record)?)?;
    fs::rename(pending, root.join(name))?;
    Ok(())
}

async fn read<T: DeserializeOwned>(root: &Path, name: &str) -> Result<T> {
    if lan::enabled() {
        return lan::receive(name).await;
    }
    let path = root.join(name);
    timeout(Duration::from_secs(45), async {
        while !path.try_exists()? {
            sleep(Duration::from_millis(5)).await;
        }
        net::load(&path)
    })
    .await
    .with_context(|| format!("waiting for {name}"))?
}

async fn interrupt_after_prefix(dir: &Path) -> Result<()> {
    let partial = dir.join("partial-results");
    loop {
        if partial.try_exists()? {
            for entry in fs::read_dir(&partial)? {
                if entry?.metadata()?.len() >= FIRST_PREFIX as u64 {
                    // Exit without dropping the endpoint or flushing application state.
                    std::process::exit(INTERRUPTED);
                }
            }
        }
        sleep(Duration::from_millis(1)).await;
    }
}

async fn consume(root: &Path, interrupt: bool, results: usize) -> Result<()> {
    let dir = root.join("consumer");
    let receiver = Peer::open(None).await?;
    let stage = if interrupt { "first" } else { "restart" };
    publish(
        root,
        stage,
        &(peer::recipient(&dir)?, receiver.address().id),
    )?;
    let key = verifying(
        &read::<String>(
            root,
            if interrupt {
                "authority"
            } else {
                "restart-authority"
            },
        )
        .await?,
    )?;
    let mut stream = Sha256::new();
    for index in 0..results {
        let name = if interrupt {
            "initial-ticket".to_owned()
        } else {
            format!("ticket-{index}")
        };
        let ticket: Ticket = read(root, &name).await?;
        // Keep the first checkpoint across process death. Reclaim subsequent
        // scratch directories once the result has been verified and consumed.
        let scratch = private_temp().tempdir_in(&dir)?;
        let storage = if index == 0 { &dir } else { scratch.path() };
        if interrupt {
            tokio::select! {
                result = receiver.fetch_result(&ticket, &key, storage, true) => {
                    result?;
                    anyhow::bail!("first download finished before interruption");
                }
                result = interrupt_after_prefix(storage) => return result,
            }
        }
        let (permit, cipher, proof) = receiver.fetch_result(&ticket, &key, storage, true).await?;
        ensure!(proof.verify(&key)? == permit && digest(&cipher) == permit.sha256);
        let plaintext = peer::decrypt(&dir, &cipher)?;
        stream.update(&plaintext);
        publish(
            root,
            &format!("receipt-{index}"),
            &(proof, digest(&plaintext)),
        )?;
    }
    publish(root, "stream", &hex::encode(stream.finalize()))?;
    receiver.ep.close().await;
    Ok(())
}

fn consumer(root: &Path, stage: &str) -> Result<tokio::process::Child> {
    let test = if lan::enabled() {
        "lan_results"
    } else {
        "encrypted_results"
    };
    Ok(Command::new(env::current_exe()?)
        .args(["--ignored", "--exact", test, "--nocapture"])
        .current_dir(root)
        .env("POOL_SOAK_CHILD", stage)
        .kill_on_drop(true)
        .spawn()?)
}

async fn exercise(root: &Path, source: Peer, dir: &Path, total: usize) -> Result<()> {
    let results = total.div_ceil(PAYLOAD);
    let authority = generate_signing_key()?;
    let key = authority.verifying_key();
    publish(root, "authority", &hex::encode(key.as_bytes()))?;
    let serving = source.clone();
    let path = dir.to_owned();
    let service = tokio::spawn(async move { serving.serve(path, key).await });
    let mut child = (!lan::enabled())
        .then(|| consumer(root, "first"))
        .transpose()?;
    let (recipient, mut receiver): (String, String) = read(root, "first").await?;
    let tenant = Uuid::new_v4();
    let mut stream = Sha256::new();
    let start = Instant::now();
    let mut encrypted = 0;
    let mut chunks = 0;
    for index in 0..results {
        let mut clear = vec![0; PAYLOAD.min(total - index * PAYLOAD)];
        rand::rngs::OsRng.fill_bytes(&mut clear);
        stream.update(&clear);
        let cipher = peer::encrypt(&recipient, &clear)?;
        let content = Content::EncryptedResult;
        let mut permit = Permit {
            transfer: Uuid::new_v4(),
            result_recipient: recipient.clone(),
            source: source.address().id,
            receiver: receiver.clone(),
            tenant,
            attempt: Uuid::new_v4(),
            fence: 1,
            content,
            sha256: peer::save(dir, tenant, content, &cipher)?,
            bytes: cipher.len().try_into()?,
            expires: UtcInstant::now() + PERMIT_LIFETIME,
        };
        let issue = |p: &Permit, name: &str| -> Result<()> {
            publish(
                root,
                name,
                &Ticket {
                    peer: source.address(),
                    permit: sign(&authority, "peer-read", p)?,
                },
            )
        };
        if index == 0 {
            issue(&permit, "initial-ticket")?;
            if let Some(first) = child.as_mut() {
                await_interruption(first).await?;
                child = Some(consumer(root, "restart")?);
            }
            let (same_recipient, next): (String, String) = read(root, "restart").await?;
            ensure!(same_recipient == recipient && receiver != next);
            check_admission(dir, &permit, &key)?;
            publish(root, "restart-authority", &hex::encode(key.as_bytes()))?;
            receiver = next;
            permit.receiver = receiver.clone();
            permit.transfer = Uuid::new_v4();
            permit.expires = UtcInstant::now() + PERMIT_LIFETIME;
        }
        issue(&permit, &format!("ticket-{index}"))?;
        let (proof, hash): (TransferProof, String) =
            read(root, &format!("receipt-{index}")).await?;
        ensure!(proof.verify(&key)? == permit && hash == digest(&clear));
        check_admission(dir, &permit, &key)?;
        let report: SourceReport = net::load(
            &dir.join("transfer-reports")
                .join(permit.transfer.to_string()),
        )?;
        ensure!(report.permit.signature == proof.permit.signature);
        ensure!(report.source.signature == proof.source.signature);
        let segment = permit
            .verify_source(&proof.source)?
            .context("missing segment proof")?;
        let offset = segment.offset as usize;
        if index == 0 {
            ensure!((FIRST_PREFIX..cipher.len()).contains(&offset));
            println!("resumed_bytes={offset} first_result_bytes={}", cipher.len());
        } else {
            ensure!(offset == 0);
        }
        ensure!(segment.prefix_sha256 == digest(&cipher[..offset]));
        ensure!(segment.suffix_sha256 == digest(&cipher[offset..]));
        encrypted += cipher.len();
        chunks += cipher.len().div_ceil(RESULT_CHUNK_BYTES);
        // Only the one acknowledged synthetic blob exists in this private fixture.
        let mut blobs = fs::read_dir(dir.join("blobs"))?;
        let artifact = blobs.next().context("missing result")??;
        ensure!(blobs.next().is_none());
        fs::remove_file(artifact.path())?;
        if (index + 1) % 32 == 0 {
            println!(
                "verified_results={} elapsed_ms={}",
                index + 1,
                start.elapsed().as_millis()
            );
        }
    }
    if let Some(mut child) = child {
        ensure!(
            timeout(Duration::from_secs(30), child.wait())
                .await??
                .success()
        );
    }
    ensure!(read::<String>(root, "stream").await? == hex::encode(stream.finalize()));
    ensure!(!service.is_finished());
    let status = compute_client::peer_budget::status(dir)?;
    let admissions = status["admission_reports_pending"]
        .as_u64()
        .context("admissions")?;
    let sent = status["source_reports_pending"]
        .as_u64()
        .context("reports")?;
    let partial = status["source_transfers_unconfirmed"]
        .as_u64()
        .context("starts")?;
    // A fast sender may hand the entire first blob to QUIC before noticing
    // the disconnect. Only the restarted consumer returns a signed receipt.
    ensure!(
        admissions == results as u64 + 1 && sent >= results as u64 && sent + partial == admissions
    );
    println!("admissions={admissions} source_reports={sent} unconfirmed_starts={partial}");
    service.abort();
    source.ep.close().await;
    println!(
        "verified_plaintext={total} ciphertext={encrypted} chunks={chunks} receipts={results} elapsed_ms={}",
        start.elapsed().as_millis()
    );
    Ok(())
}

async fn await_interruption(first: &mut tokio::process::Child) -> Result<()> {
    ensure!(
        timeout(Duration::from_secs(30), first.wait())
            .await??
            .code()
            == Some(INTERRUPTED)
    );
    Ok(())
}

#[tokio::test]
#[ignore = "opt-in Linux loopback soak via scripts/test-peer-soak.sh"]
async fn encrypted_results() -> Result<()> {
    ensure!(!lan::enabled());
    ensure!(env::var("POOL_PEER_BIND")? == "127.0.0.1:0");
    ensure!(env::var("POOL_ALLOWED_PRIVATE_PEERS")? == "127.0.0.1");
    run(LOOPBACK_BYTES).await
}

#[tokio::test]
#[ignore = "two private hosts only via scripts/test-peer-pair.py"]
async fn lan_results() -> Result<()> {
    lan::check()?;
    let total = match env::var("POOL_SOAK_MIB").as_deref() {
        Ok("32") => SMOKE_BYTES,
        Ok("1024") => LOOPBACK_BYTES,
        _ => anyhow::bail!("select 32 or 1024 MiB"),
    };
    run(total).await
}

async fn run(total: usize) -> Result<()> {
    let results = total.div_ceil(PAYLOAD);
    ensure!(env::var_os("POOL_PEER_ADVERTISE").is_none());
    if !lan::relay() {
        ensure!(env::var("POOL_NETWORK_SCOPE")? == "private-lan");
        ensure!(env::var_os("POOL_RELAY_URL").is_none());
    }
    if let Ok(stage) = env::var("POOL_SOAK_CHILD") {
        return consume(&env::current_dir()?, stage == "first", results).await;
    }
    let root = private_temp().tempdir()?;
    if !lan::enabled() || lan::receiving() {
        peer::init(&root.path().join("consumer"))?;
    }
    if lan::receiving() {
        let mut first = consumer(root.path(), "first")?;
        await_interruption(&mut first).await?;
        let mut second = consumer(root.path(), "restart")?;
        ensure!(
            timeout(
                Duration::from_secs(if total == SMOKE_BYTES { 150 } else { 870 }),
                second.wait()
            )
            .await??
            .success()
        );
        return Ok(());
    }
    let dir = root.path().join("provider");
    peer::init(&dir)?;
    // Account for conservative full-size reservation of the interrupted grant.
    let limits = serde_json::json!({
        "bytes_per_hour": (results + 1) * MAX_BLOB, "grants_per_hour": results + 1,
    });
    net::private(&dir.join("peer-limits.json"), serde_json::to_vec(&limits)?)?;
    let source = Peer::open(Some(&dir)).await?;
    if lan::relay() {
        ensure!(source.address().direct.is_empty());
    }
    exercise(root.path(), source, &dir, total).await
}
