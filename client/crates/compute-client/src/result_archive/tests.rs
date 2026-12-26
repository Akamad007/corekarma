use super::*;
use axum::{
    Json, Router,
    routing::{get, post},
};
use compute_protocol::{
    clock::UtcInstant,
    crypto::{generate_signing_key, sign, verify},
    domain::{Kind, Manifest, Quote, Resources, Template},
    peer::{Content, Delivery, Permit, ResultRead, ResultRequest, Ticket, TransferProof},
};
use rand::{RngCore, SeedableRng};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

#[test]
fn task_pages_must_be_complete_unique_and_ordered() -> Result<()> {
    let job = Uuid::new_v4();
    let task = Uuid::new_v4();
    let first = json!({"job":job,"detail":{"task_count":2},"tasks":[{"shard":0,"task":task,
        "attempt":Uuid::new_v4(),"output_sha256":digest(b"out"),"state":"awaiting_delivery","can_download":true,
        "input":{"input_sha256":digest(b"in"),"parameters":{"kind":"line-stats"}}}],"next_after":task});
    let mut plan = Plan::default();
    assert_eq!(plan.page(job, &first)?, Some(task));
    ensure!(plan.page(job, &first).is_err());
    ensure!(Plan::default().page(Uuid::new_v4(), &first).is_err());
    for (path, bad) in [
        ("/tasks/0/state", json!("failed")),
        ("/next_after", Value::Null),
        ("/tasks/0/shard", json!(1)),
        ("/detail/task_count", json!(10_001)),
        ("/tasks/0/output_sha256", json!("../input")),
        ("/tasks/0/attempt", json!(Uuid::nil())),
    ] {
        let mut page = first.clone();
        *page.pointer_mut(path).unwrap() = bad;
        ensure!(Plan::default().page(job, &page).is_err());
    }
    Ok(())
}

// Synthetic stereo 16-bit PCM. Distinct high-entropy inputs produce sufficiently
// large FLAC files to exercise an archive above the per-result transport limit.
fn wav(seed: u64, bytes: usize) -> Vec<u8> {
    let mut data = Vec::from(*b"RIFF");
    data.extend(((bytes + 36) as u32).to_le_bytes());
    data.extend(b"WAVEfmt ");
    data.extend(16u32.to_le_bytes());
    data.extend(1u16.to_le_bytes());
    data.extend(2u16.to_le_bytes());
    data.extend(48000u32.to_le_bytes());
    data.extend(192000u32.to_le_bytes());
    data.extend(4u16.to_le_bytes());
    data.extend(16u16.to_le_bytes());
    data.extend(b"data");
    data.extend((bytes as u32).to_le_bytes());
    data.resize(44 + bytes, 0);
    rand::rngs::StdRng::seed_from_u64(seed).fill_bytes(&mut data[44..]);
    data
}

#[tokio::test]
#[ignore = "requires loopback peer policy and Python 3"]
async fn verified_media_delivery() -> Result<()> {
    ensure!(std::env::var("POOL_PEER_BIND")? == "127.0.0.1:0");
    media::<10>(
        1,
        if cfg!(debug_assertions) {
            4096
        } else {
            1 << 20
        },
        4,
    )
    .await
}

#[tokio::test]
#[ignore = "opt-in Linux media transfer, requires 3 GiB temp and Python 3"]
async fn gigabyte_media_delivery() -> Result<()> {
    ensure!(std::env::var("POOL_PEER_BIND")? == "127.0.0.1:0");
    ensure!(!cfg!(debug_assertions), "use --release");
    media::<256>(8, 4 << 20, 128).await
}

async fn media<const COUNT: usize>(peers: usize, samples: usize, interrupt: usize) -> Result<()> {
    ensure!(std::env::var("POOL_ALLOWED_PRIVATE_PEERS")? == "127.0.0.1");
    ensure!(std::env::var("POOL_NETWORK_SCOPE")? == "private-lan");
    ensure!(
        std::env::var_os("POOL_RELAY_URL").is_none()
            && std::env::var_os("POOL_PEER_ADVERTISE").is_none()
    );
    let root = tempfile::tempdir()?;

    let client = root.path().join("client");
    let output = tempfile::tempdir()?;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(output.path(), std::fs::Permissions::from_mode(0o700))?;
    peer::init(&client)?;
    let mut sources = Vec::new();
    for n in 0..peers {
        let dir = root.path().join(format!("provider-{n}"));
        peer::init(&dir)?;
        sources.push((peer::Peer::open(Some(&dir)).await?, dir));
    }
    let owner = peer::identity(&client)?.verifying_key();
    let recipient = peer::recipient(&client)?;
    let authority = generate_signing_key()?;
    let public = authority.verifying_key();
    let job = Uuid::new_v4();
    let tenant = Uuid::new_v4();
    let occurrence = Uuid::new_v4();
    let confirmed = Arc::new(AtomicUsize::new(0));
    let tickets = Arc::new(AtomicUsize::new(0));
    let mut rows = Vec::new();
    let mut copies = Vec::new();
    let mut expected = Vec::new();
    let mut total_clear = 0;
    let mut app=Router::new().route("/v1/me",get(move ||async move{
        Json(json!({"tenant":tenant,"dispatch_public":hex::encode(public.as_bytes()),"result_segment_evidence":true}))
    }));
    for shard in 0..COUNT {
        let task = Uuid::new_v4();
        let attempt = Uuid::new_v4();
        // The large run pairs each input with eight distinct approved
        // compression levels. All endpoints retain their normal cache limits.
        let (source, provider) = &sources[shard % peers];
        let wav = wav((shard / peers) as u64, samples);
        let compression = (shard % peers) as u8;
        let clear = compute_workloads::media::flac(&wav, compression)?;
        total_clear += clear.len();
        expected.push(digest(&clear));
        let encrypted = peer::encrypt(&recipient, &clear)?;
        let sha = peer::save(provider, tenant, Content::EncryptedResult, &encrypted)?;
        let input = Shard {
            input_sha256: peer::save(&client, tenant, Content::Input, &wav)?,
            parameters: Parameters::WavFlac { compression },
        };
        rows.push(
            json!({"shard":shard,"task":task,"attempt":attempt,"input":input,
            "output_sha256":sha,"state":"awaiting_delivery","can_download":true}),
        );
        if COUNT == 10 {
            copies.push((attempt, sha.clone(), clear));
        }
        let resources = Resources {
            cpu_millis: 1000,
            ram_mib: 256,
            scratch_mib: 16,
            gpus: 0,
        };
        let now = UtcInstant::now();
        let manifest = Manifest {
            credit_share: None,
            protocol: compute_protocol::PROTOCOL,
            node: Uuid::new_v4(),
            tenant,
            job,
            occurrence,
            task,
            attempt,
            fence: 1,
            template: Template {
                kind: Kind::WavFlac,
                version: 1,
                image: format!("pool/wav-flac@sha256:{}", digest(b"fixture")),
                publisher: "test".into(),
                sbom_sha256: digest(b"sbom"),
                provenance_sha256: digest(b"evidence"),
                license: "Apache-2.0".into(),
                max: resources.clone(),
                timeout_s: 120,
                output_bytes: 8 << 20,
            },
            shard: input.clone(),
            pool: "demo".into(),
            isolation: "runsc-cpu-v1".into(),
            resources,
            gpu_vram_mib: None,
            gpu_uuids: vec![],
            quote: Quote {
                asset: "owner".into(),
                meter: "cpu-v1".into(),
                cpu_rate: 0,
                gpu_rate: 0,
                budget: 0,
                hardware_class: None,
                gpu_board: None,
                gpu_overflow: None,
            },
            max_output_bytes: 8 << 20,
            output: format!("attempts/{tenant}/{attempt}/result"),
            timeout_s: 100,
            recovery_s: 180,
            result_recipient: recipient.clone(),
            issued: now,
            launch_by: now + time::Duration::seconds(20),
            expires: now + time::Duration::seconds(120),
        };
        let proof = sign(&authority, "dispatch", &manifest)?;
        let issuer = authority.clone();
        let address = source.address();
        let count = tickets.clone();
        let target = recipient.clone();
        let len = encrypted.len() as u32;
        app = app
            .route(
                &format!("/v1/attempts/{attempt}/dispatch"),
                get(move || async move { Json(proof) }),
            )
            .route(
                &format!("/v1/results/{sha}/ticket"),
                post(move |Json(request): Json<ResultRequest>| async move {
                    let read: ResultRead =
                        verify(&owner, "result-read", &request.authorization).unwrap();
                    assert_eq!(read.attempt, Some(attempt));
                    assert_eq!(read.result_sha256, sha);
                    count.fetch_add(1, Ordering::SeqCst);
                    let permit = Permit {
                        transfer: Uuid::new_v4(),
                        result_recipient: target,
                        source: address.id.clone(),
                        receiver: read.receiver,
                        tenant,
                        attempt,
                        fence: 1,
                        content: Content::EncryptedResult,
                        sha256: sha,
                        bytes: len,
                        expires: UtcInstant::now() + time::Duration::seconds(40),
                    };
                    Json(Delivery {
                        ticket: Ticket {
                            peer: address,
                            permit: sign(&issuer, "peer-read", &permit).unwrap(),
                        },
                        input_sha256: input.input_sha256,
                        template: "wav-flac".into(),
                        parameters: input.parameters,
                        job,
                        task,
                    })
                }),
            );
    }
    let accepted = confirmed.clone();
    let acked = confirmed.clone();
    // Lose the last confirmation before it commits. Keep the first request
    // so the fixture can require exactly the same signed body on retry.
    let lost = Arc::new(std::sync::Mutex::new(None::<Value>));
    let unavailable = lost.clone();
    let last_request = lost.clone();
    let app = app
        .route(
            &format!("/v1/jobs/{job}"),
            get(move |axum::extract::Query(query):axum::extract::Query<std::collections::HashMap<String,Uuid>>| async move {
                for row in rows.iter_mut().take(accepted.load(Ordering::SeqCst)) {
                    row["state"] = json!("accepted");
                    row["can_download"] = json!(false);
                }
                if unavailable.lock().unwrap().is_some() {
                    rows[COUNT-1]["can_download"] = json!(false);
                }
                let start=query.get("after").map_or(0,|id|1+rows.iter().position(|r|r["task"]==json!(id)).unwrap());
                let end=(start+100).min(COUNT);
                let next=(end<COUNT).then(||rows[end-1]["task"].clone());
                Json(json!({"job":job,"tasks":&rows[start..end],"detail":{"task_count":COUNT},"next_after":next}))
            }),
        )
        .route(
            "/v1/results/transfer",
            post(move |Json(t): Json<TransferProof>| async move {
                t.verify(&public).unwrap();
                Json(json!({}))
            }),
        )
        .route(
            "/v1/results/ack",
            post(move |Json(body): Json<Value>| async move {
                let permit: Permit = verify(
                    &public,
                    "peer-read",
                    &serde_json::from_value(body["permit"].clone()).unwrap(),
                )
                .unwrap();
                assert_eq!(
                    verify::<Permit>(
                        &owner,
                        "validated-result",
                        &serde_json::from_value(body["validation"].clone()).unwrap()
                    )
                    .unwrap(),
                    permit
                );
                permit.verify_receipt(&serde_json::from_value(body["receipt"].clone()).unwrap()).unwrap();
                if acked.load(Ordering::SeqCst) == COUNT - 1 {
                    let mut first = last_request.lock().unwrap();
                    if let Some(previous) = first.as_ref() {
                        assert_eq!(previous, &body);
                    } else {
                        *first = Some(body);
                        return Json(json!({"accepted":false}));
                    }
                }
                let n = acked.fetch_add(1, Ordering::SeqCst);
                // Persisted server-side but not confirmed to the caller on one task.
                Json(json!({"accepted":n+1!=interrupt}))
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let api = Api::loopback_fixture(listener.local_addr()?)?;
    let control = tokio::spawn(async move { axum::serve(listener, app).await });
    let mut services = tokio::task::JoinSet::new();
    for (source, dir) in sources {
        services.spawn(async move { source.serve(dir, public).await });
    }
    let account = api.account_namespace(tenant);
    for (attempt, sha, bytes) in &copies {
        // A prior pickup may have saved a file but failed to acknowledge
        // it. All pending rows must still go through real peer delivery.
        peer::save_download(&client, sha, bytes)?;
        saved_result::remember(
            &client,
            saved_result::Reference {
                account: &account,
                job,
                attempt: *attempt,
                ciphertext_sha256: sha,
            },
            bytes,
        )?;
    }
    let collect = || {
        export(
            &api,
            &client,
            job,
            output.path(),
            2 + (total_clear as u64).div_ceil(MIB),
        )
    };
    let error = collect().await.unwrap_err();
    assert!(
        error.to_string().contains(&format!("task {interrupt} ")),
        "{error:#}"
    );
    assert_eq!(confirmed.load(Ordering::SeqCst), interrupt);
    ensure!(!output.path().join("results.tar").exists());
    let failure = collect().await.unwrap_err();
    assert!(
        failure.to_string().contains(&format!("task {COUNT} ")),
        "{failure:#}"
    );
    assert_eq!(confirmed.load(Ordering::SeqCst), COUNT - 1);
    assert_eq!(tickets.load(Ordering::SeqCst), COUNT);
    ensure!(lost.lock().unwrap().is_some());
    assert_eq!(services.len(), peers);
    services.shutdown().await;
    ensure!(!output.path().join("results.tar").exists());
    let checkpoint = output.path().join("export.json");
    let saved = std::fs::read(&checkpoint)?;
    ensure!(saved.windows(b"peer-read".len()).any(|s| s == b"peer-read"));
    // A broken signature must never authorize the retry.
    let mut tampered: Value = serde_json::from_slice(&saved)?;
    tampered["signature"] = json!("invalid");
    std::fs::write(&checkpoint, serde_json::to_vec(&tampered)?)?;
    ensure!(collect().await.is_err());
    assert_eq!(confirmed.load(Ordering::SeqCst), COUNT - 1);
    std::fs::write(&checkpoint, saved)?;
    let result = collect().await?;
    ensure!(!std::fs::read_to_string(checkpoint)?.contains("peer-read"));
    println!(
        "replayed_confirmation={COUNT} providers_online=0 additional_tickets=0 identical_signed_body=true"
    );
    assert_eq!(result, collect().await?);
    assert_eq!(tickets.load(Ordering::SeqCst), COUNT);
    assert_eq!(confirmed.load(Ordering::SeqCst), COUNT);
    assert_eq!(result["tasks"], COUNT);
    if !cfg!(debug_assertions) {
        ensure!(result["bytes"].as_u64().unwrap() > 8 << 20);
    }
    let status = std::process::Command::new("python3")
        .args([
            "-I",
            "-B",
            "-c",
            r#"
import hashlib,json,sys,tarfile
with tarfile.open(sys.argv[1],"r|") as tar:
    for n,entry in enumerate(tar):
        assert entry.isreg() and entry.mode==0o600
        data=tar.extractfile(entry).read()
        if n==0:
            assert entry.name=="index.json"
            files=json.loads(data)["files"]
        else:
            assert entry.name==files[n-1]["file"]==f"task-{n:05}.flac"
            assert data.startswith(b"fLaC")
            assert hashlib.sha256(data).hexdigest()==sys.argv[1+n]
    assert n==len(files)==len(sys.argv)-2
"#,
        ])
        .arg(output.path().join("results.tar"))
        .args(expected)
        .status()?;
    ensure!(status.success());
    println!(
        "verified_media_tasks={COUNT} providers={peers} resumed_after={interrupt} plaintext_bytes={total_clear} archive_bytes={}",
        result["bytes"]
    );
    if let Some((attempt, sha, data)) = copies.last() {
        // Every row is now accepted and no longer downloadable. Start with
        // an empty archive directory, without any running provider.
        let recovered = tempfile::tempdir()?;
        std::fs::set_permissions(recovered.path(), std::fs::Permissions::from_mode(0o700))?;
        let restore = || export(&api, &client, job, recovered.path(), 32);
        let path = client.join("downloads").join(sha);
        let reference = || saved_result::Reference {
            account: &account,
            job,
            attempt: *attempt,
            ciphertext_sha256: sha,
        };
        let mut changed = data.clone();
        changed[0] ^= 1;
        std::fs::write(&path, &changed)?;
        // Even changing the local digest record in tandem cannot bypass
        // recomputation from the original input and authenticated shard.
        saved_result::remember(&client, reference(), &changed)?;
        let failure = restore().await.unwrap_err();
        assert!(
            failure
                .to_string()
                .contains("task 10 could not be verified locally"),
            "{failure:#}"
        );
        ensure!(!recovered.path().join("results.tar").exists());
        std::fs::write(path, data)?;
        saved_result::remember(&client, reference(), data)?;
        assert_eq!(restore().await?, result);
        assert_eq!(tickets.load(Ordering::SeqCst), COUNT);
        assert_eq!(confirmed.load(Ordering::SeqCst), COUNT);
        println!(
            "verified_saved_results={COUNT} providers_online=0 additional_tickets=0 additional_confirmations=0"
        );
    }
    control.abort();
    Ok(())
}
