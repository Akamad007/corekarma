//! Small real QUIC transfers with controlled delays on the loopback interface.
use super::*;
use compute_protocol::crypto::{generate_signing_key, sign};
use tokio::time::timeout;

fn direct(peer: &Peer) -> Result<EndpointAddr> {
    let a = peer.address();
    Ok(EndpointAddr::from_parts(
        a.id.parse()?,
        a.direct.into_iter().map(TransportAddr::Ip),
    ))
}

#[test]
fn offline_cache_cleanup_isolates_bad_entries_and_keeps_fresh_results() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let cache = tmp.path().join("origin");
    init(&cache)?;
    let tenant = Uuid::new_v4();
    let result = Content::EncryptedResult;
    let stale = save(&cache, tenant, result, b"age-encryption.org/v1\nstale")?;
    let fresh = save(&cache, tenant, result, b"age-encryption.org/v1\nfresh")?;
    let stale = blob(&cache, tenant, result, &stale)?;
    let unknown = cache.join("blobs/result-not-a-compute-pool-artifact");
    let bad = cache.join("blobs/unexpected-directory");
    let staged = cache.join(format!("staged-{}", Uuid::new_v4()));
    fs::create_dir(&bad)?;
    fs::write(&unknown, b"keep")?;
    fs::write(&staged, b"interrupted cache write")?;
    for path in [&stale, &unknown] {
        fs::File::open(path)?.set_times(
            fs::FileTimes::new()
                .set_modified(SystemTime::now() - MAX_RESULT_RETENTION - Duration::from_secs(1)),
        )?;
    }

    let _lock = cache_lock(&cache)?;
    assert!(scan(&cache).is_err());
    assert!(!stale.exists());
    assert!(!staged.exists());
    assert_eq!(fs::read(unknown)?, b"keep");
    assert!(bad.is_dir());
    assert!(blob(&cache, tenant, result, &fresh)?.is_file());
    Ok(())
}

#[test]
fn retention_pages_are_bounded_ordered_and_skip_unrelated_files() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("peer");
    init(&dir)?;
    let old = SystemTime::now() - RETENTION - Duration::from_secs(60);
    let times = fs::FileTimes::new().set_modified(old);
    let sha = digest(b"shared");
    let result = Content::EncryptedResult;
    let total = 2 * RESULT_RETENTION_BATCH + 1;
    for id in (1..=total).rev() {
        let path = blob(&dir, Uuid::from_u128(id as u128), result, &sha)?;
        fs::File::create_new(path)?.set_times(times)?;
    }
    let input = blob(&dir, Uuid::nil(), Content::Input, &sha)?;
    fs::File::create_new(&input)?.set_times(times)?;
    let young = blob(&dir, Uuid::nil(), result, &sha)?;
    fs::File::create_new(&young)?;
    let mut cursor = None;
    let mut seen = Vec::new();
    for expected in [RESULT_RETENTION_BATCH, RESULT_RETENTION_BATCH, 1, 0] {
        let page = retention_candidates(&dir, cursor.as_deref())?;
        assert_eq!(page.len(), expected);
        for (name, (key, _)) in page {
            seen.push(key.tenant.as_u128());
            cursor = Some(name);
        }
    }
    assert_eq!(seen, (1..=total as u128).collect::<Vec<_>>());
    assert!(input.exists() && young.exists());
    Ok(())
}

#[test]
fn retention_rechecks_repairs_and_symlinks_before_removal() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("peer");
    init(&dir)?;
    let tenant = Uuid::new_v4();
    let output = b"age-encryption.org/v1\nrepaired";
    let old = SystemTime::now() - RETENTION - Duration::from_secs(60);
    let time = save_result(&dir, tenant, output, old)?;
    let path = blob(&dir, tenant, Content::EncryptedResult, &digest(output))?;
    let pending =
        || -> Result<Vec<_>> { Ok(retention_candidates(&dir, None)?.into_values().collect()) };
    let first = pending()?;
    assert_eq!(first.len(), 1);
    let replacement = dir.join("replacement");
    net::private(&replacement, output)?;
    fs::File::open(&replacement)?.set_times(fs::FileTimes::new().set_modified(time))?;
    fs::rename(replacement, &path)?;
    remove_cleared(&dir, first)?;
    assert_eq!(fs::read(&path)?, output);

    let second = pending()?;
    let target = dir.join("preserve");
    fs::rename(&path, &target)?;
    std::os::unix::fs::symlink(&target, &path)?;
    assert!(remove_cleared(&dir, second).is_err());
    assert!(retention_candidates(&dir, None).is_err());
    assert!(path.is_symlink());
    assert_eq!(fs::read(target)?, output);
    Ok(())
}

fn permit(source: &Peer, receiver: &Peer, tenant: Uuid, recipient: String) -> Permit {
    Permit {
        transfer: Uuid::new_v4(),
        tenant,
        attempt: Uuid::new_v4(),
        fence: 1,
        content: Content::Input,
        sha256: digest(b"science"),
        bytes: 7,
        result_recipient: recipient,
        receiver: receiver.address().id,
        source: source.address().id,
        expires: UtcInstant::now() + time::Duration::seconds(2),
    }
}

#[test]
fn damaged_result_cache_is_replaced_without_extending_retention() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let cache = tmp.path().join("origin");
    init(&cache)?;
    let tenant = Uuid::new_v4();
    let data = b"age-encryption.org/v1\nencrypted test bytes";
    let sha = digest(data);
    let path = blob(&cache, tenant, Content::EncryptedResult, &sha)?;
    let now = SystemTime::now();
    let stored_at = save_result(&cache, tenant, data, now - Duration::from_secs(120))?;
    let corrupt = |len| -> Result<()> {
        fs::write(&path, vec![b'x'; len])?;
        fs::File::open(&path)?.set_times(fs::FileTimes::new().set_modified(stored_at))?;
        Ok(())
    };
    corrupt(data.len())?;
    let old = net::open_leaf(&path)?;
    assert_eq!(save_result(&cache, tenant, data, now)?, stored_at);
    assert_eq!(net::bounded_file(&path)?, data);
    assert_eq!(net::read_bounded(&old)?, vec![b'x'; data.len()]);

    fs::OpenOptions::new()
        .write(true)
        .open(&path)?
        .set_len(MAX_BLOB as u64 + 1)?;
    fs::File::open(&path)?.set_times(fs::FileTimes::new().set_modified(stored_at))?;
    assert_eq!(save_result(&cache, tenant, data, now)?, stored_at);
    assert_eq!(net::bounded_file(&path)?, data);

    corrupt(data.len())?;
    let expired_at = now - MAX_RESULT_RETENTION - Duration::from_secs(1);
    fs::File::open(&path)?.set_times(fs::FileTimes::new().set_modified(expired_at))?;
    let observed = fs::metadata(&path)?.modified()?;
    assert_eq!(save_result(&cache, tenant, data, now)?, observed);
    assert!(!path.exists());
    Ok(())
}

#[test]
fn damaged_input_cache_still_fails_closed() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let cache = tmp.path().join("origin");
    init(&cache)?;
    let tenant = Uuid::new_v4();
    let data = b"science";
    let sha = save(&cache, tenant, Content::Input, data)?;
    let path = blob(&cache, tenant, Content::Input, &sha)?;
    fs::write(&path, b"changed")?;
    assert!(save(&cache, tenant, Content::Input, data).is_err());
    assert_eq!(net::bounded_file(&path)?, b"changed");
    Ok(())
}

#[test]
fn result_storage_time_survives_restaging() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let cache = tmp.path().join("origin");
    init(&cache)?;
    let tenant = Uuid::new_v4();
    let data = b"age-encryption.org/v1\nencrypted test bytes";
    let path = blob(&cache, tenant, Content::EncryptedResult, &digest(data))?;
    let now = SystemTime::now();
    let stored_at = now - Duration::from_secs(120);
    let effective = save_result(&cache, tenant, data, stored_at)?;
    assert!(effective <= stored_at);
    assert_eq!(fs::metadata(&path)?.modified()?, effective);
    assert_eq!(save_result(&cache, tenant, data, now)?, effective);
    fs::remove_file(&path)?;
    assert_eq!(save_result(&cache, tenant, data, stored_at)?, effective);
    fs::remove_file(&path)?;
    let expired_at = now - MAX_RESULT_RETENTION - Duration::from_secs(1);
    assert_eq!(save_result(&cache, tenant, data, expired_at)?, expired_at);
    assert!(!path.exists());
    Ok(())
}

#[tokio::test]
#[ignore = "requires UDP loopback: POOL_PEER_BIND=127.0.0.1:0 POOL_ALLOWED_PRIVATE_PEERS=127.0.0.1"]
async fn provider_initiates_direct_pickup_and_preserves_signed_chunk_receipt() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let origin = tmp.path().join("origin");
    let download = tmp.path().join("download");
    init(&origin)?;
    init(&download)?;
    let producer = Peer::open(Some(&origin)).await?;
    let receiver = Peer::open(None).await?;
    let key = generate_signing_key()?;
    let verifying = key.verifying_key();
    let recipient = recipient(&download)?;
    let ciphertext = encrypt(&recipient, &vec![7; result_chunks::CHUNK + 17])?;
    let mut permit = permit(&producer, &receiver, Uuid::new_v4(), recipient);
    permit.content = Content::EncryptedResult;
    permit.sha256 = save(&origin, permit.tenant, permit.content, &ciphertext)?;
    permit.bytes = ciphertext.len().try_into()?;
    let signed = sign(&key, "peer-read", &permit)?;
    let remote = receiver.address();
    let source = tokio::spawn({
        let producer = producer.clone();
        let permit = permit.clone();
        async move {
            producer
                .connect_to_receiver(&origin, &verifying, permit, remote)
                .await
        }
    });

    // The requester has no route to the worker and makes no outbound connection.
    let conn = timeout(
        Duration::from_secs(8),
        receiver.provider_connection(producer.ep.id(), permit.transfer),
    )
    .await??;
    let (mut send, mut recv) = conn.open_bi().await?;
    let offset = result_chunks::CHUNK;
    let prefix_sha256 = digest(&ciphertext[..offset]);
    send.write_all(&serde_json::to_vec(&result_chunks::Request {
        permit: signed.clone(),
        offset: offset.try_into()?,
        prefix_sha256: prefix_sha256.clone(),
    })?)
    .await?;
    send.finish()?;
    let mut accepted = [1];
    timeout(Duration::from_secs(8), recv.read_exact(&mut accepted)).await??;
    assert_eq!(accepted, [0]);
    let suffix = &ciphertext[offset..];
    let mut chunk_hash = [0; 64];
    recv.read_exact(&mut chunk_hash).await?;
    assert_eq!(&chunk_hash[..], digest(suffix).as_bytes());
    let mut actual = vec![0; suffix.len()];
    recv.read_exact(&mut actual).await?;
    assert_eq!(actual, suffix);
    let source_receipt = serde_json::from_slice(&recv.read_to_end(4096).await?)?;
    let proof = TransferProof {
        permit: signed,
        source: source_receipt,
        receipt: sign(
            &receiver.signer,
            RESULT_SEGMENT_RECEIVED,
            &ResultSegment {
                permit,
                offset: offset.try_into()?,
                prefix_sha256,
                suffix_sha256: digest(suffix),
            },
        )?,
    };
    proof.verify(&key.verifying_key())?;
    timeout(Duration::from_secs(8), source).await???;
    receiver.ep.close().await;
    producer.ep.close().await;
    Ok(())
}

#[tokio::test]
#[ignore = "requires UDP loopback: POOL_PEER_BIND=127.0.0.1:0 POOL_ALLOWED_PRIVATE_PEERS=127.0.0.1"]
async fn result_resumes_persisted_chunks_after_quic_disconnect() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let origin = tmp.path().join("origin");
    let download = tmp.path().join("download");
    init(&origin)?;
    init(&download)?;
    let producer = Peer::open(Some(&origin)).await?;
    let receiver = Peer::open(None).await?;
    let server = generate_signing_key()?;
    let r = recipient(&download)?;
    let original = vec![4; result_chunks::CHUNK * 3];
    let cipher = encrypt(&r, &original)?;
    let mut p = permit(&producer, &receiver, Uuid::new_v4(), r);
    p.expires = UtcInstant::now() + time::Duration::seconds(15);
    p.content = Content::EncryptedResult;
    p.sha256 = save(&origin, p.tenant, p.content, &cipher)?;
    p.bytes = cipher.len() as u32;
    let ticket = Ticket {
        peer: producer.address(),
        permit: sign(&server, "peer-read", &p)?,
    };
    let first = cipher[..result_chunks::CHUNK].to_vec();
    let interrupted = tokio::spawn({
        let ep = producer.ep.clone();
        let disk = download.clone();
        let second = cipher[result_chunks::CHUNK..result_chunks::CHUNK * 2].to_vec();
        async move {
            let conn = ep.accept().await.context("source closed")?.await?;
            assert_eq!(conn.alpn(), result_chunks::SEGMENT_ALPN);
            let (mut out, mut incoming) = conn.accept_bi().await?;
            let request: result_chunks::Request =
                serde_json::from_slice(&incoming.read_to_end(16384).await?)?;
            assert_eq!(request.offset, 0);
            out.write_all(&[0]).await?;
            out.write_all(digest(&first).as_bytes()).await?;
            out.write_all(&first).await?;
            out.write_all(digest(&second).as_bytes()).await?;
            out.write_all(&second[..4096]).await?;
            timeout(Duration::from_secs(5), async {
                loop {
                    let saved = fs::read_dir(disk.join("partial-results"))?
                        .next()
                        .transpose()?
                        .context("missing result checkpoint")?;
                    if saved.metadata()?.len() == first.len() as u64 {
                        return anyhow::Ok(());
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await??;
            conn.close(0u32.into(), b"test disconnect");
            anyhow::Ok(())
        }
    });
    let key = server.verifying_key();
    assert!(
        timeout(
            Duration::from_secs(8),
            receiver.fetch_result(&ticket, &key, &download, true)
        )
        .await?
        .is_err()
    );
    timeout(Duration::from_secs(8), interrupted)
        .await
        .context(
            "provider never observed the initial transfer; check loopback peer configuration",
        )???;
    let (_, checkpoint) = result_chunks::Checkpoint::load(&download, &p)?;
    assert_eq!(checkpoint, cipher[..result_chunks::CHUNK]);
    receiver.ep.close().await;
    let receiver = Peer::open(None).await?;
    p.receiver = receiver.address().id;
    p.transfer = Uuid::new_v4();
    p.expires = UtcInstant::now() + time::Duration::seconds(15);
    let server_task = tokio::spawn({
        let producer = producer.clone();
        let origin = origin.clone();
        async move { producer.serve(origin, key).await }
    });
    let ticket = Ticket {
        peer: producer.address(),
        permit: sign(&server, "peer-read", &p)?,
    };
    let (active, _) = result_chunks::Checkpoint::load(&download, &p)?;
    let busy = timeout(
        Duration::from_secs(5),
        receiver.fetch_result(&ticket, &key, &download, true),
    )
    .await?
    .unwrap_err();
    assert!(busy.downcast_ref::<ResultCheckpointBusy>().is_some());
    drop(active);

    let (confirmed, bytes, proof) = receiver
        .fetch_result(&ticket, &key, &download, true)
        .await?;
    assert_eq!(confirmed, p);
    assert_eq!(proof.verify(&key)?, p);
    let segment = p
        .verify_receipt(&proof.receipt)?
        .context("missing signed suffix")?;
    assert_eq!(p.verify_source(&proof.source)?, Some(segment.clone()));
    assert_eq!(segment.offset as usize, result_chunks::CHUNK);
    assert_eq!(
        segment.prefix_sha256,
        digest(&cipher[..result_chunks::CHUNK])
    );
    assert_eq!(
        segment.suffix_sha256,
        digest(&cipher[result_chunks::CHUNK..])
    );
    let persisted: SourceReport =
        net::load(&origin.join("transfer-reports").join(p.transfer.to_string()))?;
    assert_eq!(persisted.source.signature, proof.source.signature);

    assert_eq!(bytes, cipher);
    assert_eq!(decrypt(&download, &bytes)?, original);
    // The final chunk is smaller than the fixed frame size. Persisting it makes
    // delivery proof retries possible even after all output bytes arrived.
    let (_, complete) = result_chunks::Checkpoint::load(&download, &p)?;
    assert_eq!(complete, cipher);
    Peer::clear_result_checkpoint(&download, &p)?;
    assert_eq!(fs::read_dir(download.join("partial-results"))?.count(), 0);

    for _ in 0..32 {
        let mut other = p.clone();
        other.attempt = Uuid::new_v4();
        let (mut checkpoint, data) = result_chunks::Checkpoint::load(&download, &other)?;
        assert!(data.is_empty());
        checkpoint.append(0, &cipher[..result_chunks::CHUNK])?;
    }
    p.transfer = Uuid::new_v4();
    p.expires = UtcInstant::now() + time::Duration::seconds(15);
    let ticket = Ticket {
        peer: producer.address(),
        permit: sign(&server, "peer-read", &p)?,
    };
    let (_, bytes, proof) = receiver
        .fetch_result(&ticket, &key, &download, false)
        .await?;
    assert_eq!(bytes, cipher);
    assert_eq!(proof.verify(&key)?.transfer, p.transfer);
    assert!(p.verify_receipt(&proof.receipt)?.is_none());
    Peer::clear_result_checkpoint(&download, &p)?;
    assert_eq!(fs::read_dir(download.join("partial-results"))?.count(), 32);
    server_task.abort();
    producer.ep.close().await;
    receiver.ep.close().await;
    Ok(())
}

#[test]
fn cache_maintenance_reclaims_idle_checkpoints_and_keeps_active_transfers() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().join("peer");
    init(&root)?;
    let p = Permit {
        transfer: Uuid::new_v4(),
        tenant: Uuid::new_v4(),
        attempt: Uuid::new_v4(),
        fence: 1,
        content: Content::EncryptedResult,
        sha256: digest(b"result"),
        bytes: (result_chunks::CHUNK * 2) as u32,
        result_recipient: recipient(&root)?,
        receiver: digest(b"receiver"),
        source: digest(b"source"),
        expires: UtcInstant::now() + time::Duration::seconds(15),
    };
    let dir = root.join("partial-results");
    let sweep = || -> Result<usize> {
        let _lock = cache_lock(&root)?;
        scan(&root)?;
        Ok(fs::read_dir(&dir)?.count())
    };
    let (active, _) = result_chunks::Checkpoint::load(&root, &p)?;
    assert_eq!(sweep()?, 1);
    assert!(result_chunks::Checkpoint::load(&root, &p).is_err());
    drop(active);
    assert_eq!(sweep()?, 0);

    let (mut active, _) = result_chunks::Checkpoint::load(&root, &p)?;
    let prefix = vec![4; result_chunks::CHUNK];
    active.append(0, &prefix)?;
    assert_eq!(sweep()?, 1);
    let path = fs::read_dir(&dir)?
        .next()
        .context("missing checkpoint")??
        .path();
    let old = SystemTime::now() - RETENTION - Duration::from_secs(1);
    fs::File::open(&path)?.set_times(fs::FileTimes::new().set_modified(old))?;
    assert_eq!(sweep()?, 1);
    drop(active);
    assert_eq!(sweep()?, 0);
    Ok(())
}
#[tokio::test]
#[ignore = "requires UDP loopback"]
async fn service_closes_its_live_connection_on_process_signal() -> Result<()> {
    use iroh::endpoint::ConnectionError;
    use tokio::process::Command;
    const CHILD: &str = "POOL_TEST_PEER_SIGNAL_DIR";

    if let Some(path) = std::env::var_os(CHILD) {
        let dir = PathBuf::from(path);
        return Peer::run_service(&dir, async |peer| {
            net::publish_result(&dir.join("address"), &serde_json::to_vec(&peer.address())?)?;
            let conn = peer.ep.accept().await.context("listener closed")?.await?;
            let mut ready = conn.open_uni().await?;
            ready.write_all(b"ready").await?;
            ready.finish()?;
            std::future::pending().await
        })
        .await;
    }
    let receiver = Peer::open(None).await?;
    for signal in [libc::SIGTERM, libc::SIGINT] {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().join("source");
        init(&dir)?;
        let mut child = Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "peer::deadline_tests::service_closes_its_live_connection_on_process_signal",
                "--ignored",
            ])
            .env(CHILD, &dir)
            .kill_on_drop(true)
            .spawn()?;
        let addr: Address = timeout(Duration::from_secs(10), async {
            while !dir.join("address").exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            net::load(&dir.join("address"))
        })
        .await??;
        let remote = timeout(
            Duration::from_secs(5),
            receiver.ep.connect(
                EndpointAddr::from_parts(
                    addr.id.parse()?,
                    addr.direct.into_iter().map(TransportAddr::Ip),
                ),
                ALPN,
            ),
        )
        .await??;
        let ready = timeout(Duration::from_secs(5), async {
            remote
                .accept_uni()
                .await?
                .read_to_end(5)
                .await
                .map_err(anyhow::Error::from)
        })
        .await??;
        assert_eq!(ready, b"ready");
        // Only signal our child. Its PID stays reserved until wait reaps it.
        let pid = i32::try_from(child.id().context("child exited")?)?;
        ensure!(
            unsafe { libc::kill(pid, signal) } == 0,
            "could not signal child"
        );
        let reason = timeout(Duration::from_secs(5), remote.closed()).await?;
        assert!(
            matches!(reason, ConnectionError::ApplicationClosed(ref code) if code.error_code == 0u32.into()),
            "{reason:?}"
        );
        assert!(
            timeout(Duration::from_secs(5), child.wait())
                .await??
                .success()
        );
    }
    receiver.ep.close().await;
    Ok(())
}

#[tokio::test]
#[ignore = "requires UDP loopback"]
async fn remote_peer_observes_clean_close_on_success_error_and_cancellation() -> Result<()> {
    use iroh::endpoint::ConnectionError;
    use tokio::sync::oneshot;

    let source = Peer::open(None).await?;
    for outcome in ["success", "error", "cancel"] {
        let addr = direct(&source)?;
        let (connected, observed) = oneshot::channel();
        let (finish, wait) = oneshot::channel();
        let operation = tokio::spawn(Peer::with_endpoint(None, async move |receiver| {
            let conn = receiver.ep.connect(addr, ALPN).await?;
            // Keep a connection and endpoint handle alive in the observing task.
            // Merely dropping the last connection handle cannot pass this check.
            connected
                .send((receiver.ep.clone(), conn))
                .ok()
                .context("observer left")?;
            wait.await?;
            ensure!(outcome == "success", "fixture operation failed");
            Ok(())
        }));
        let incoming = timeout(Duration::from_secs(5), source.ep.accept())
            .await?
            .context("listener closed")?;
        let remote = timeout(Duration::from_secs(5), incoming).await??;
        let (endpoint, _connection) = timeout(Duration::from_secs(5), observed).await??;
        if outcome == "cancel" {
            operation.abort();
            assert!(operation.await.unwrap_err().is_cancelled());
        } else {
            finish.send(()).unwrap();
            assert_eq!(operation.await?.is_ok(), outcome == "success");
        }
        let reason = timeout(Duration::from_secs(5), remote.closed()).await?;
        assert!(
            matches!(reason, ConnectionError::ApplicationClosed(ref code) if code.error_code == 0u32.into()),
            "{reason:?}"
        );
        timeout(Duration::from_secs(5), async {
            while !endpoint.is_closed() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await?;
        assert!(!source.ep.is_closed());
    }
    source.ep.close().await;
    Ok(())
}

#[tokio::test]
#[ignore = "requires UDP loopback"]
async fn admitted_source_failure_survives_restart_without_delivery_proof() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("source");
    init(&dir)?;
    let source = Peer::open(Some(&dir)).await?;
    let receiver = Peer::open(None).await?;
    let server = generate_signing_key()?;
    let tenant = Uuid::new_v4();
    let hash = save(&dir, tenant, Content::Input, b"science")?;
    configure_input_receivers(&dir, &[], true)?;
    // A benign fixture simulates a local disk returning the wrong contents.
    fs::write(blob(&dir, tenant, Content::Input, &hash)?, b"changed")?;
    let mut p = permit(&source, &receiver, tenant, recipient(&dir)?);
    p.expires = UtcInstant::now() + time::Duration::seconds(10);
    let grant = sign(&server, "peer-read", &p)?;
    let source_key = source.signer.verifying_key();
    let task = tokio::spawn({
        let source = source.clone();
        let dir = dir.clone();
        let key = server.verifying_key();
        async move { source.serve(dir, key).await }
    });
    let conn = receiver.ep.connect(direct(&source)?, ALPN).await?;
    let (mut tx, mut rx) = conn.open_bi().await?;
    tx.write_all(&serde_json::to_vec(&grant)?).await?;
    tx.finish()?;
    let first = timeout(Duration::from_secs(4), rx.read_chunk(1024)).await?;
    assert!(!matches!(first, Ok(Some(_))));
    task.abort();
    let _ = task.await;
    source.ep.close().await;
    receiver.ep.close().await;
    let spool = dir.join("transfer-admissions");
    assert_eq!(report_count(&spool)?, 1);
    assert_eq!(report_count(&dir.join("transfer-reports"))?, 0);
    let record: SourceReport = net::load(&spool.join(p.transfer.to_string()))?;
    assert_eq!(
        verify::<Permit>(&source_key, "peer-admitted", &record.source)?,
        p
    );
    assert!(verify::<Permit>(&source_key, "peer-served", &record.source).is_err());
    Ok(())
}

#[tokio::test]
#[ignore = "requires UDP loopback"]
async fn an_unpinned_receiver_gets_no_plaintext_prefix() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("source");
    init(&dir)?;
    let source = Peer::open(Some(&dir)).await?;
    let receiver = Peer::open(None).await?;
    let server = generate_signing_key()?;
    let tenant = Uuid::new_v4();
    save(&dir, tenant, Content::Input, b"science")?;
    let task = tokio::spawn({
        let serving = source.clone();
        let dir = dir.clone();
        let key = server.verifying_key();
        async move { serving.serve(dir, key).await }
    });
    // Observe the first bytes on the wire. A high-level fetch error alone
    // could conceal an early write followed by a missing completion receipt.
    for pins in [None, Some(vec![]), Some(vec![source.address().id])] {
        if let Some(keys) = pins {
            fs::write(
                dir.join("trusted-input-receivers.json"),
                serde_json::to_vec(&keys)?,
            )?;
        }
        let conn = receiver.ep.connect(direct(&source)?, ALPN).await?;
        let (mut tx, mut rx) = conn.open_bi().await?;
        let p = permit(&source, &receiver, tenant, recipient(&dir)?);
        tx.write_all(&serde_json::to_vec(&sign(&server, "peer-read", &p)?)?)
            .await?;
        tx.finish()?;
        let first = timeout(Duration::from_secs(4), rx.read_chunk(1024)).await?;
        ensure!(
            !matches!(first, Ok(Some(_))),
            "source released a plaintext prefix"
        );
    }
    assert!(!dir.join("peer-usage.json").exists());
    assert_eq!(report_count(&dir.join("transfer-started"))?, 0);
    task.abort();
    source.ep.close().await;
    receiver.ep.close().await;
    Ok(())
}

#[tokio::test]
#[ignore = "requires UDP loopback"]
async fn fresh_and_resumed_reads_require_a_current_grant_for_the_connected_receiver() -> Result<()>
{
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("source");
    init(&dir)?;
    let source = Peer::open(Some(&dir)).await?;
    let receiver = Peer::open(None).await?;
    let other_receiver = Peer::open(None).await?;
    let server = generate_signing_key()?;
    let other_signer = generate_signing_key()?;
    let recipient = recipient(&dir)?;
    let tenant = Uuid::new_v4();
    let cipher = encrypt(&recipient, &vec![7; result_chunks::CHUNK + 8])?;
    let hash = save(&dir, tenant, Content::EncryptedResult, &cipher)?;
    let task = tokio::spawn({
        let source = source.clone();
        let dir = dir.clone();
        let key = server.verifying_key();
        async move { source.serve(dir, key).await }
    });

    for (protocol, offset) in [
        (ALPN, 0),
        (result_chunks::SEGMENT_ALPN, 0),
        (result_chunks::ALPN, result_chunks::CHUNK),
        (result_chunks::SEGMENT_ALPN, result_chunks::CHUNK),
    ] {
        for (case, named_receiver, signer, lifetime) in [
            ("expired", &receiver, &server, -1),
            ("other receiver", &other_receiver, &server, 20),
            ("other signer", &receiver, &other_signer, 20),
            ("authorized", &receiver, &server, 20),
        ] {
            let conn = receiver.ep.connect(direct(&source)?, protocol).await?;
            let (mut tx, mut rx) = conn.open_bi().await?;
            let mut grant = permit(&source, named_receiver, tenant, recipient.clone());
            grant.content = Content::EncryptedResult;
            grant.sha256 = hash.clone();
            grant.bytes = cipher.len().try_into()?;
            grant.expires = UtcInstant::now() + time::Duration::seconds(lifetime);
            let envelope = sign(signer, "peer-read", &grant)?;
            let request = if protocol == ALPN {
                serde_json::to_vec(&envelope)?
            } else {
                serde_json::to_vec(&result_chunks::Request {
                    permit: envelope,
                    offset: offset.try_into()?,
                    prefix_sha256: digest(&cipher[..offset]),
                })?
            };
            tx.write_all(&request).await?;
            tx.finish()?;
            if case == "authorized" {
                let frame =
                    timeout(Duration::from_secs(4), rx.read_to_end(cipher.len() + 4096)).await??;
                if protocol == ALPN {
                    assert!(frame.starts_with(&cipher));
                } else {
                    let first = &cipher[offset..(offset + result_chunks::CHUNK).min(cipher.len())];
                    assert_eq!(frame.first(), Some(&0));
                    assert_eq!(frame.get(1..65), Some(digest(first).as_bytes()));
                    assert_eq!(frame.get(65..65 + first.len()), Some(first));
                }
            } else {
                let first = timeout(Duration::from_secs(4), rx.read_chunk(1)).await?;
                assert!(
                    !matches!(first, Ok(Some(_))),
                    "{case} at offset {offset} received data"
                );
                for spool in [
                    "transfer-admissions",
                    "transfer-started",
                    "transfer-reports",
                ] {
                    assert!(!dir.join(spool).join(grant.transfer.to_string()).exists());
                }
            }
        }
    }
    task.abort();
    source.ep.close().await;
    receiver.ep.close().await;
    other_receiver.ep.close().await;
    Ok(())
}

#[tokio::test]
#[ignore = "requires UDP loopback"]
async fn source_retains_payload_when_the_local_cache_or_audit_spool_is_unavailable() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("peer");
    init(&dir)?;
    let source = Peer::open(Some(&dir)).await?;
    let receiver = Peer::open(None).await?;
    let server = generate_signing_key()?;
    let tenant = Uuid::new_v4();
    fs::write(
        dir.join("trusted-input-receivers.json"),
        serde_json::to_vec(&[receiver.address().id])?,
    )?;
    save(&dir, tenant, Content::Input, b"science")?;
    let key = server.verifying_key();
    let task = tokio::spawn({
        let source = source.clone();
        let dir = dir.clone();
        async move { source.serve(dir, key).await }
    });
    for busy in [true, false] {
        let conn = receiver.ep.connect(direct(&source)?, ALPN).await?;
        let (mut tx, mut rx) = conn.open_bi().await?;
        let lock = if busy {
            Some(cache_lock(&dir)?)
        } else {
            let spool = dir.join("transfer-reports");
            fs::create_dir_all(&spool)?;
            for _ in 0..REPORT_LIMIT {
                fs::File::create(spool.join(Uuid::new_v4().to_string()))?;
            }
            None
        };
        let mut p = permit(&source, &receiver, tenant, recipient(&dir)?);
        if busy {
            p.expires = UtcInstant::now() + time::Duration::milliseconds(600);
        }
        tx.write_all(&serde_json::to_vec(&sign(&server, "peer-read", &p)?)?)
            .await?;
        tx.finish()?;
        // Read the first chunk directly, independently of receipt validation.
        // A reset after a partial transfer must not hide already released data.
        let first = timeout(Duration::from_secs(4), rx.read_chunk(1024)).await?;
        ensure!(!matches!(first, Ok(Some(_))), "source released payload");
        if busy {
            ensure!(
                UtcInstant::now() >= p.expires,
                "expected cache wait until grant expiry"
            );
        }
        drop(lock);
        assert!(!dir.join("peer-usage.json").exists());
        assert_eq!(report_count(&dir.join("transfer-started"))?, 0);
    }
    task.abort();
    source.ep.close().await;
    receiver.ep.close().await;
    Ok(())
}

#[tokio::test]
#[ignore = "requires UDP loopback"]
async fn receiver_ends_a_stalled_read_at_the_signed_expiry() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("identity");
    init(&dir)?;
    let origin = Peer::open(Some(&dir)).await?;
    let receiver = Peer::open(None).await?;
    let server = generate_signing_key()?;
    let p = permit(&origin, &receiver, Uuid::new_v4(), recipient(&dir)?);
    let ticket = Ticket {
        peer: origin.address(),
        permit: sign(&server, "peer-read", &p)?,
    };
    let arrived = Arc::new(tokio::sync::Notify::new());
    let ready = arrived.clone();
    let listener = origin.ep.clone();
    let task = tokio::spawn(async move {
        let conn = listener.accept().await.context("endpoint closed")?.await?;
        let (_tx, mut rx) = conn.accept_bi().await?;
        rx.read_to_end(16384).await?;
        ready.notify_one();
        std::future::pending::<()>().await;
        anyhow::Ok(())
    });
    let key = server.verifying_key();
    let exchange = async {
        let (result, ()) = tokio::join!(receiver.fetch(&ticket, &key), arrived.notified());
        assert!(result.is_err());
        ensure!(
            UtcInstant::now() >= p.expires,
            "receiver returned before the expiry"
        );
        anyhow::Ok(())
    };
    let result = timeout(Duration::from_secs(6), exchange).await;
    task.abort();
    origin.ep.close().await;
    receiver.ep.close().await;
    result??;
    Ok(())
}

#[tokio::test]
async fn withdrawing_trust_while_a_grant_waits_prevents_admission() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("peer");
    init(&dir)?;
    let key = generate_signing_key()?;
    let p = Permit {
        transfer: Uuid::new_v4(),
        attempt: Uuid::new_v4(),
        tenant: Uuid::new_v4(),
        fence: 1,
        content: Content::Input,
        sha256: digest(b"science"),
        bytes: 7,
        result_recipient: recipient(&dir)?,
        receiver: "01".repeat(32),
        source: "02".repeat(32),
        expires: UtcInstant::now() + time::Duration::seconds(10),
    };
    configure_input_receivers(&dir, &[], true)?;
    let envelope = sign(&key, "peer-read", &p)?;
    let lock = cache_lock(&dir)?;
    let mut pending = Box::pin(crate::peer_budget::reserve(
        &dir,
        &p,
        &envelope,
        &key,
        permit_deadline(&p)?,
    ));
    assert!(futures_util::poll!(&mut pending).is_pending());
    fs::remove_file(dir.join("trusted-input-receivers.json"))?;
    drop(lock);
    assert!(pending.await.is_err());
    assert_eq!(input_trust_status(&dir)["mode"], "deny");
    assert!(!dir.join("peer-usage.json").exists());
    assert_eq!(report_count(&dir.join("transfer-started"))?, 0);
    Ok(())
}

#[tokio::test]
async fn interrupted_send_preserves_the_signed_start_across_reopen() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path().join("peer");
    init(&dir)?;
    let key = generate_signing_key()?;
    let p = Permit {
        transfer: Uuid::new_v4(),
        attempt: Uuid::new_v4(),
        tenant: Uuid::new_v4(),
        fence: 1,
        content: Content::Input,
        sha256: digest(b"science"),
        bytes: 7,
        result_recipient: recipient(&dir)?,
        receiver: "01".repeat(32),
        source: "02".repeat(32),
        expires: UtcInstant::now() + time::Duration::seconds(10),
    };
    fs::write(
        dir.join("trusted-input-receivers.json"),
        serde_json::to_vec(&[&p.receiver])?,
    )?;
    let envelope = sign(&key, "peer-read", &p)?;
    crate::peer_budget::reserve(&dir, &p, &envelope, &key, permit_deadline(&p)?).await?;
    // A new uploader can recover this persisted admission without a live sender.
    let admissions = dir.join("transfer-admissions");
    assert!(
        send_report_batch(&admissions, "peer-admitted", |_| async {
            anyhow::bail!("offline")
        })
        .await
        .is_err()
    );
    assert_eq!(report_count(&admissions)?, 1);
    let expected = p.clone();
    let verifier = key.verifying_key();
    send_report_batch(&admissions, "peer-admitted", |report| {
        let expected = expected.clone();
        async move {
            let admitted: Permit = verify(&verifier, "peer-admitted", &report.source)?;
            let grant: Permit = verify(&verifier, "peer-read", &report.permit)?;
            assert_eq!(admitted, expected);
            assert_eq!(grant, admitted);
            assert!(verify::<Permit>(&verifier, "peer-served", &report.source).is_err());
            report_ack(&report)
        }
    })
    .await?;
    assert_eq!(report_count(&admissions)?, 0);
    let started = dir.join("transfer-started").join(p.transfer.to_string());
    let recorded: Envelope = net::load(&started)?;
    let read: Permit = verify(&key.verifying_key(), "peer-read", &recorded)?;
    assert_eq!(p.transfer, read.transfer);
    assert_eq!(
        crate::peer_budget::status(&dir)?["source_transfers_unconfirmed"],
        1
    );
    assert_eq!(report_count(&dir.join("transfer-reports"))?, 0);
    assert!(
        crate::peer_budget::reserve(&dir, &p, &envelope, &key, permit_deadline(&p)?)
            .await
            .is_err()
    );
    fs::File::open(&started)?
        .set_modified(SystemTime::now() - RETENTION - Duration::from_secs(1))?;
    scan(&dir)?;
    assert!(!started.exists());
    assert_eq!(report_count(&dir.join("transfer-reports"))?, 0);
    Ok(())
}

#[tokio::test]
async fn malformed_receipt_does_not_delay_healthy_receipts_to_another_sweep() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let spool = tmp.path().join("transfer-reports");
    fs::create_dir(&spool)?;
    let old = spool.join(Uuid::new_v4().to_string());
    let (id, report) = sample_report()?;
    let new = spool.join(id.to_string());
    net::private(&old, b"{")?;
    net::private(&new, serde_json::to_vec(&report)?)?;
    fs::File::open(&old)?.set_modified(SystemTime::now() - Duration::from_secs(60))?;
    let result = send_report_batch(&spool, "peer-served", |report| async move {
        assert_eq!(report_ack(&report)?.recorded, id);
        report_ack(&report)
    })
    .await;
    assert!(result.is_err());
    assert!(!new.exists() && old.exists());
    Ok(())
}

#[tokio::test]
async fn stalled_and_rejected_reports_leave_other_upload_slots_available() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let spool = tmp.path().join("transfer-reports");
    fs::create_dir(&spool)?;
    let ((slow, slow_report), (rejected, rejected_report), (healthy, healthy_report)) =
        (sample_report()?, sample_report()?, sample_report()?);
    for (id, report, age) in [
        (slow, slow_report, 60),
        (rejected, rejected_report, 50),
        (healthy, healthy_report, 40),
    ] {
        let path = spool.join(id.to_string());
        net::private(&path, serde_json::to_vec(&report)?)?;
        fs::File::open(path)?.set_modified(SystemTime::now() - Duration::from_secs(age))?;
    }
    let slow_request_started = std::cell::Cell::new(false);
    let sweep = send_report_batch(&spool, "peer-served", |report| {
        let started = &slow_request_started;
        async move {
            let ack = report_ack(&report)?;
            if ack.recorded == slow {
                started.set(true);
                return std::future::pending().await;
            }
            if ack.recorded == rejected {
                anyhow::bail!("coordinator rejected this report");
            }
            Ok(ack)
        }
    });
    tokio::select! {
        result = sweep => panic!("slow request should still be pending: {result:?}"),
        result = timeout(Duration::from_secs(1), async {
            let path = spool.join(healthy.to_string());
            while path.exists() {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        }) => result?,
    }
    assert!(slow_request_started.get());
    assert!(!spool.join(healthy.to_string()).exists());
    assert!(spool.join(slow.to_string()).exists());
    assert!(spool.join(rejected.to_string()).exists());
    Ok(())
}

fn report_ack(report: &SourceReport) -> Result<SourceReportAck> {
    Ok(SourceReportAck {
        recorded: serde_json::from_str::<Permit>(&report.permit.payload)?.transfer,
        purpose: report.source.purpose.clone(),
        signature: report.source.signature.clone(),
    })
}

fn sample_report() -> Result<(Uuid, SourceReport)> {
    let key = generate_signing_key()?;
    #[expect(
        deprecated,
        reason = "exercise the X25519 recipient format used by v1 peers"
    )]
    let recipient = age::x25519::Identity::generate().to_public().to_string();
    let p = Permit {
        transfer: Uuid::new_v4(),
        attempt: Uuid::new_v4(),
        tenant: Uuid::new_v4(),
        fence: 1,
        content: Content::Input,
        sha256: digest(b"sample"),
        bytes: 6,
        result_recipient: recipient,
        receiver: "01".repeat(32),
        source: hex::encode(key.verifying_key().as_bytes()),
        expires: UtcInstant::now() + time::Duration::seconds(10),
    };
    Ok((
        p.transfer,
        SourceReport {
            permit: sign(&key, "peer-read", &p)?,
            source: sign(&key, "peer-served", &p)?,
        },
    ))
}

#[tokio::test]
async fn upload_requires_exact_ack_and_preserves_replaced_record() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let spool = tmp.path().join("transfer-reports");
    fs::create_dir(&spool)?;
    let (id, report) = sample_report()?;
    let file = spool.join(id.to_string());
    net::private(&file, serde_json::to_vec(&report)?)?;
    for field in ["recorded", "purpose", "signature", "legacy", "empty"] {
        assert!(
            send_report_batch(&spool, "peer-served", |r| async move {
                let mut ack = serde_json::to_value(report_ack(&r)?)?;
                match field {
                    "recorded" => ack[field] = serde_json::json!(Uuid::new_v4()),
                    "purpose" => ack[field] = "peer-admitted".into(),
                    "signature" => ack[field] = "00".repeat(64).into(),
                    "legacy" => ack = serde_json::json!({"recorded":id}),
                    _ => ack = serde_json::json!({}),
                }
                Ok(serde_json::from_value(ack)?)
            })
            .await
            .is_err()
        );
        assert!(file.is_file());
    }
    let original = serde_json::to_vec(&report)?;
    send_report_batch(&spool, "peer-served", |r| {
        let replacement = tmp.path().join("replacement");
        net::private(&replacement, &original).unwrap();
        fs::rename(replacement, &file).unwrap();
        async move { report_ack(&r) }
    })
    .await?;
    assert_eq!(fs::read(&file)?, original);
    send_report_batch(&spool, "peer-served", |r| async move { report_ack(&r) }).await?;
    assert!(!file.exists());
    Ok(())
}

#[tokio::test]
async fn invalid_queue_name_purpose_or_size_never_reaches_network() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let (id, report) = sample_report()?;
    let bytes = serde_json::to_vec(&report)?;
    for (name, purpose, data) in [
        (Uuid::new_v4(), "peer-served", bytes.clone()),
        (id, "peer-admitted", bytes),
        (id, "peer-served", vec![b' '; 65537]),
    ] {
        let spool = tempfile::tempdir_in(tmp.path())?;
        let file = spool.path().join(name.to_string());
        net::private(&file, data)?;
        assert!(
            send_report_batch(spool.path(), purpose, |_| async {
                panic!("invalid upload")
            })
            .await
            .is_err()
        );
        assert!(file.is_file());
    }
    Ok(())
}
