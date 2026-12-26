use anyhow::{Result, ensure};
use clap::{Parser, Subcommand};
use compute_client::peer::{self, Peer};

use compute_client::net::{self, Api, Connection, ScheduleControl};
use compute_protocol::{
    clock::UtcInstant,
    crypto::{generate_signing_key, sign, signing},
    domain::*,
    schedule::{Timing, upcoming},
};
use serde_json::{Value, json};
use std::{fs, path::PathBuf};
use uuid::Uuid;
#[derive(Parser)]
struct Opt {
    #[command(flatten)]
    connection: Connection,
    #[arg(
        long,
        env = "POOL_PEER_DIR",
        default_value = ".pool-peer",
        global = true
    )]
    peer_dir: PathBuf,
    #[command(subcommand)]
    cmd: Cmd,
}
#[derive(Clone, clap::ValueEnum)]
enum PaymentRecord {
    Order,
    Operation,
}
#[derive(Subcommand)]
enum Cmd {
    /// Serve scoped consumer tools to a local MCP host over stdio.
    Mcp {
        /// Inspect account data without submitting work or acknowledging results.
        #[arg(long)]
        read_only: bool,
        /// Enable payment actions supported by the pool and this credential.
        #[arg(long, conflicts_with = "read_only")]
        allow_payments: bool,
    },
    /// Submit an explicit batch file and print one receipt per request.
    SubmitBatch {
        file: PathBuf,
    },
    Login {
        access_token_file: PathBuf,
        out: PathBuf,
    },
    Refund {
        operation: Uuid,
        order: Uuid,
        cents: i64,
    },
    Withdraw {
        operation: Uuid,
        cents: i64,
    },
    Purchase {
        order: Uuid,
        cents: i64,
    },
    /// Read the saved state of your Checkout order, refund or provider transfer.
    PaymentStatus {
        kind: PaymentRecord,
        id: Uuid,
    },
    Onboard,
    /// Connect the kit MCP launcher to an already paired Docker desktop.
    DesktopMcp {
        /// Enable job actions with a separate submission credential.
        #[arg(long)]
        jobs: bool,
    },
    /// Run the packaged client with a private setup link and a persistent peer volume.
    ContainerDesktop,
    /// Open the installed Linux or Mac client's loopback setup dashboard.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    NativeApp,
    /// Check whether the local container dashboard answers HTTP without unlocking it.
    DesktopHealth,
    /// Print the local address and unlock code inside the running client container.
    DesktopUrl,
    /// Start the authenticated peer and the loopback browser UI together.
    Desktop {
        #[arg(long, default_value_t = 0)]
        port: u16,
    },
    Dashboard {
        #[arg(long, default_value_t = 0)]
        port: u16,
    },
    /// List recent jobs or continue after the last job UUID from a page.
    Jobs {
        #[arg(long)]
        after: Option<Uuid>,
    },
    /// Independently check the signatures in a saved trace page using trusted public keys.
    VerifyTrace {
        trace: PathBuf,
        #[arg(long)]
        server: PathBuf,
        #[arg(long)]
        publisher: PathBuf,
        #[arg(long)]
        supervisor: PathBuf,
        #[arg(long)]
        consumer: PathBuf,
    },
    /// Show signed evidence, peer check-ins, usage and financial state.
    Trace {
        attempt: Uuid,
        #[arg(long)]
        after: Option<Uuid>,
    },
    Balances,
    /// List recent usage or continue after the last attempt UUID from a page.
    Usage {
        #[arg(long)]
        after: Option<Uuid>,
    },
    /// Calculate a GPU offer in micro-units of the selected asset, offline.
    GpuRate {
        board: String,
        #[arg(long)]
        compute_unit_rate: u32,
        #[arg(long)]
        vram_gib_rate: u32,
    },
    PeerInit,
    /// Replace the providers allowed to receive plaintext inputs. No key files clears trust.
    PeerTrust {
        /// Trust the coordinator to select any authenticated receiver.
        #[arg(long, conflicts_with = "keys")]
        delegate_to_coordinator: bool,
        /// Independently obtained provider peer.pub files.
        keys: Vec<PathBuf>,
    },
    PeerStatus,
    PeerServe,
    Schema {
        #[arg(long)]
        schedule: bool,
        #[arg(long, conflicts_with = "schedule")]
        batch: bool,
    },
    EditSchedule {
        id: Uuid,
        definition: PathBuf,
    },
    ResumeSchedule {
        id: Uuid,
        /// Reject the change if this observed control revision is stale.
        #[arg(long)]
        control_revision: Option<i64>,
    },
    Validate {
        job: PathBuf,
    },
    Quote {
        job: PathBuf,
    },
    Preview {
        timing: PathBuf,
    },
    Submit {
        job: PathBuf,
        #[arg(long)]
        request_id: Option<Uuid>,
    },
    Schedule {
        job: PathBuf,
        #[arg(long)]
        request_id: Option<Uuid>,
        timing: PathBuf,
        #[arg(long)]
        options: Option<PathBuf>,
    },
    /// List up to 100 occurrences, newest first, with their job IDs.
    History {
        schedule: Uuid,
        /// Use the last occurrence ID from the previous page.
        #[arg(long)]
        after: Option<Uuid>,
    },
    /// Retrieve one occurrence and its saved job definition.
    ScheduleOccurrence {
        schedule: Uuid,
        occurrence: Uuid,
    },
    /// Read a schedule, including its control revision.
    ScheduleDefinition {
        schedule: Uuid,
    },
    PauseSchedule {
        schedule: Uuid,
        /// Reject the change if this observed control revision is stale.
        #[arg(long)]
        control_revision: Option<i64>,
    },
    /// Read one page of task status, using next_after to continue.
    Status {
        job: Uuid,
        #[arg(long)]
        after: Option<Uuid>,
        /// Show only tasks with pending results ready to collect.
        #[arg(long)]
        ready_only: bool,
        /// Show failed, expired, or uncollected tasks.
        #[arg(long, conflicts_with = "ready_only")]
        needs_attention: bool,
        /// Find one task by its displayed number, from 1 to 10000.
        #[arg(long, conflicts_with_all = ["after", "ready_only", "needs_attention"])]
        task_number: Option<i32>,
    },
    Cancel {
        job: Uuid,
    },
    Put {
        file: PathBuf,
        /// Validate the PCM WAV format required by the WAV-to-FLAC workload.
        #[arg(long)]
        wav_pcm: bool,
    },
    /// Collect an entire job in order. Acknowledges each verified task for settlement.
    ExportResults {
        job: Uuid,
        /// Dedicated private directory (0700). Reuse it to resume an interrupted export.
        directory: PathBuf,
        /// Hard limit including index, headers and padding, in MiB.
        #[arg(long)]
        max_mib: u64,
    },
    Get {
        #[arg(long)]
        attempt: Option<Uuid>,
        sha256: String,
        out: PathBuf,
    },
    Catalog,
    Publish {
        review: PathBuf,
    },
    RevokeTemplate {
        name: String,
        version: u32,
    },
    PublisherKeygen {
        secret: PathBuf,
        public: PathBuf,
    },
    Review {
        template: PathBuf,
        #[arg(long)]
        key: PathBuf,
        #[arg(long)]
        image_key: PathBuf,
        /// Use locally pinned Cosign trust for artifacts kept in a private registry.
        #[arg(long)]
        private_registry: bool,
        #[arg(long)]
        sbom: PathBuf,
        #[arg(long)]
        provenance: PathBuf,
        /// Operator's independently rebuilt OCI reference, builder identity and source revision.
        #[arg(long)]
        trusted_build: PathBuf,
        #[arg(long)]
        out: PathBuf,
    },
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct TrustedBuild {
    image: String,
    source_uri: String,
    git_commit: String,
    builder_id: String,
}

fn validate_build_evidence(
    t: &Template,
    trusted: &TrustedBuild,
    provenance: &Value,
    sbom: &Value,
) -> Result<()> {
    ensure!(
        t.image == trusted.image
            && !trusted.builder_id.is_empty()
            && !trusted.source_uri.is_empty()
            && matches!(trusted.git_commit.len(), 40 | 64)
            && trusted
                .git_commit
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
        "independent build or revision mismatch"
    );
    ensure!(
        provenance
            .pointer("/runDetails/builder/id")
            .and_then(Value::as_str)
            == Some(&trusted.builder_id)
            && provenance
                .pointer("/buildDefinition/resolvedDependencies")
                .and_then(Value::as_array)
                .is_some_and(
                    |deps| deps.iter().any(|dep| dep["uri"] == trusted.source_uri
                        && dep["digest"]["gitCommit"] == trusted.git_commit)
                ),
        "provenance does not match the reviewed source and builder"
    );
    ensure!(
        sbom["spdxVersion"] == "SPDX-2.3"
            && sbom["packages"].as_array().is_some_and(|p| !p.is_empty()),
        "package inventory is missing"
    );
    Ok(())
}
fn attested(image: &str, trust_args: &[&str], kind: &str, expected: &[u8]) -> Result<()> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use std::io::Read;
    use std::process::{Command, Stdio};
    let expected: Value = serde_json::from_slice(expected)?;
    let mut child = Command::new("cosign")
        .arg("verify-attestation")
        .args(trust_args)
        .args(["--type", kind, image])
        .stdout(Stdio::piped())
        .spawn()?;
    let mut output = Vec::new();
    child
        .stdout
        .take()
        .ok_or_else(|| anyhow::anyhow!("attestation output unavailable"))?
        .take(8 * 1024 * 1024 + 1)
        .read_to_end(&mut output)?;
    ensure!(
        child.wait()?.success() && output.len() <= 8 * 1024 * 1024,
        "attestation verification failed"
    );
    let digest = image
        .rsplit_once("@sha256:")
        .ok_or_else(|| anyhow::anyhow!("digest required"))?
        .1;
    for item in serde_json::Deserializer::from_slice(&output).into_iter::<Value>() {
        let item = item?;
        for envelope in item
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_else(|| std::slice::from_ref(&item))
        {
            if let Some(payload) = envelope["payload"].as_str() {
                let statement: Value = serde_json::from_slice(&STANDARD.decode(payload)?)?;
                let predicate = match kind {
                    "https://slsa.dev/provenance/v1" => "https://slsa.dev/provenance/v1",
                    "spdxjson" => "https://spdx.dev/Document",
                    _ => anyhow::bail!("unknown evidence type"),
                };
                if statement["predicateType"] == predicate
                    && statement["subject"].as_array().is_some_and(|subjects| {
                        subjects
                            .iter()
                            .any(|subject| subject["digest"]["sha256"] == digest)
                    })
                    && statement["predicate"] == expected
                {
                    return Ok(());
                }
            }
        }
    }
    anyhow::bail!("signed predicate differs from supplied evidence")
}
fn checked(bin: &str, args: &[&str]) -> Result<()> {
    let result = std::process::Command::new(bin)
        .args(args)
        .stdout(std::process::Stdio::null())
        .status()?;
    ensure!(result.success(), "{bin} admission check failed");
    Ok(())
}
#[tokio::main]
async fn main() -> Result<()> {
    compute_client::diagnostics::run(execute).await
}

async fn execute(o: Opt) -> Result<()> {
    let api = || Api::new(&o.connection, None);
    let v: Value = match o.cmd {
        Cmd::Login {
            access_token_file,
            out,
        } => {
            let expires = Api::exchange_oidc(&o.connection, &access_token_file, &out).await?;
            json!({"expires":expires})
        }
        Cmd::Refund {
            operation,
            order,
            cents,
        } => {
            api()?
                .post(
                    "/v1/payments/refund",
                    &json!({"operation":operation,"order":order,"cents":cents}),
                )
                .await?
        }
        Cmd::Withdraw { operation, cents } => {
            api()?
                .post(
                    "/v1/payments/withdraw",
                    &json!({"operation":operation,"cents":cents}),
                )
                .await?
        }
        Cmd::Purchase { order, cents } => {
            api()?
                .post("/v1/payments/checkout", &json!({"id":order,"cents":cents}))
                .await?
        }
        Cmd::PaymentStatus { kind, id } => {
            let collection = match kind {
                PaymentRecord::Order => "orders",
                PaymentRecord::Operation => "operations",
            };
            api()?
                .get(&format!("/v1/payments/{collection}/{id}"))
                .await?
        }
        Cmd::Onboard => api()?.post("/v1/payments/onboard", &()).await?,
        Cmd::Trace { attempt, after } => {
            api()?
                .get_page(&format!("/v1/attempts/{attempt}/evidence"), after)
                .await?
        }
        Cmd::VerifyTrace {
            trace,
            server,
            publisher,
            supervisor,
            consumer,
        } => {
            let key = |p| compute_protocol::crypto::verifying(&fs::read_to_string(p)?);
            compute_client::evidence::check(
                &net::load(&trace)?,
                &key(server)?,
                &key(publisher)?,
                &key(supervisor)?,
                &key(consumer)?,
            )?
        }
        Cmd::Jobs { after } => api()?.get_page("/v1/jobs", after).await?,
        Cmd::Balances => api()?.get("/v1/balances").await?,
        Cmd::Usage { after } => api()?.get_page("/v1/usage", after).await?,
        Cmd::GpuRate {
            board,
            compute_unit_rate,
            vram_gib_rate,
        } => {
            let tariff = compute_protocol::gpu_tariff::GpuBoardTariff {
                board: serde_json::from_value(serde_json::Value::String(board))?,
                compute_unit_rate,
                vram_gib_rate,
            };
            anyhow::ensure!(
                tariff.prices_compute_and_memory(),
                "a paid GPU rate must price both compute and VRAM"
            );
            anyhow::ensure!(
                tariff.active_second_rate() <= 1_000_000,
                "GPU rate exceeds quote limit"
            );
            tariff.breakdown()
        }
        Cmd::Schema { schedule, batch } => {
            if batch {
                serde_json::to_value(compute_client::submission::batch_schema())?
            } else if schedule {
                serde_json::to_value(schemars::schema_for!(
                    compute_protocol::schedule::ScheduleDefinition
                ))?
            } else {
                serde_json::to_value(schemars::schema_for!(JobDef))?
            }
        }
        Cmd::ResumeSchedule {
            id,
            control_revision,
        } => {
            api()?
                .change_schedule_state(id, ScheduleControl::Resume, control_revision)
                .await?
        }
        Cmd::EditSchedule { id, definition } => {
            let d: compute_protocol::schedule::ScheduleDefinition = net::load(&definition)?;
            d.job.validate()?;
            d.options.validate()?;
            eprintln!(
                "Next occurrences (UTC): {}",
                json!(upcoming(&d.timing, UtcInstant::now(), 10)?)
            );
            net::decode_response(
                &api()?
                    .bytes(
                        reqwest::Method::PUT,
                        &format!("/v1/schedules/{id}"),
                        Some((serde_json::to_vec(&d)?.into(), "application/json")),
                    )
                    .await?,
            )?
        }
        Cmd::Validate { job } => {
            net::load::<JobDef>(&job)?.validate()?;
            json!({"valid":true})
        }
        Cmd::Quote { job } => {
            let j: JobDef = net::load(&job)?;
            j.validate()?;
            api()?.post("/v1/quote", &j).await?
        }
        Cmd::Preview { timing } => json!(upcoming(
            &net::load::<Timing>(&timing)?,
            UtcInstant::now(),
            10
        )?),
        Cmd::Submit { job, request_id } => {
            let j: JobDef = net::load(&job)?;
            j.validate()?;
            api()?.submit("/v1/jobs", &j, request_id).await?
        }
        Cmd::Schedule {
            job,
            timing,
            options,
            request_id,
        } => {
            let j: JobDef = net::load(&job)?;
            j.validate()?;
            let t: Timing = net::load(&timing)?;
            eprintln!(
                "Next occurrences (UTC): {}",
                json!(upcoming(&t, UtcInstant::now(), 10)?)
            );
            api()?
                .submit("/v1/schedules", &json!({"job":j,"timing":t,"options":options.map(|p|net::load::<compute_protocol::schedule::ScheduleOptions>(&p)).transpose()?.unwrap_or_default()}), request_id)
                .await?
        }
        Cmd::History { schedule, after } => {
            api()?
                .get_page(&format!("/v1/schedules/{schedule}"), after)
                .await?
        }
        Cmd::ScheduleOccurrence {
            schedule,
            occurrence,
        } => {
            api()?
                .get(&format!(
                    "/v1/schedules/{schedule}/occurrences/{occurrence}"
                ))
                .await?
        }
        Cmd::ScheduleDefinition { schedule } => {
            api()?
                .get(&format!("/v1/schedules/{schedule}/definition"))
                .await?
        }
        Cmd::PauseSchedule {
            schedule,
            control_revision,
        } => {
            api()?
                .change_schedule_state(schedule, ScheduleControl::Pause, control_revision)
                .await?
        }
        Cmd::Status {
            job,
            after,
            ready_only,
            needs_attention,
            task_number,
        } => {
            api()?
                .job_tasks(job, after, ready_only, needs_attention, task_number)
                .await?
        }
        Cmd::Cancel { job } => api()?.post(&format!("/v1/jobs/{job}/cancel"), &()).await?,
        Cmd::PeerStatus => compute_client::peer_budget::status(&o.peer_dir)?,
        Cmd::PeerTrust {
            keys,
            delegate_to_coordinator,
        } => {
            peer::configure_input_receivers(&o.peer_dir, &keys, delegate_to_coordinator)?;
            json!({"configured": true})
        }
        Cmd::PeerInit => {
            peer::init(&o.peer_dir)?;
            json!({"initialized":true})
        }
        Cmd::DesktopHealth => return compute_client::container_ui::desktop_health().await,
        Cmd::DesktopUrl => {
            let data = net::bounded_file(std::path::Path::new("/run/compute-client/unlock-code"))?;
            let code = std::str::from_utf8(&data)?;
            ensure!(hash_ok(code), "invalid local unlock code");
            println!("Client dashboard: http://127.0.0.1:8787/");
            println!("Client unlock code: {code}");
            return Ok(());
        }
        Cmd::SubmitBatch { file } => {
            compute_client::submission::submit_file(&api()?, &o.peer_dir, &file).await?
        }
        Cmd::Mcp {
            read_only,
            allow_payments,
        } => {
            compute_client::mcp::serve(api()?, &o.peer_dir, read_only, allow_payments).await?;
            return Ok(());
        }
        Cmd::DesktopMcp { jobs } => {
            compute_client::mcp::serve_desktop(std::path::Path::new("/state/peer"), jobs).await?;
            return Ok(());
        }
        Cmd::ContainerDesktop => {
            let dir = peer::desktop_identity(std::path::Path::new("/state"))?;
            compute_client::container_ui::run(&dir, false, |api, portal| {
                serve_peer(api, dir.clone(), Some(DesktopUi::Paired(portal)))
            })
            .await?;
            json!({"closed":true})
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        Cmd::NativeApp => {
            let dir = compute_client::container_ui::native_identity()?;
            compute_client::container_ui::run(&dir, true, |api, portal| {
                serve_peer(api, dir.clone(), Some(DesktopUi::Paired(portal)))
            })
            .await?;
            json!({"closed":true})
        }
        cmd @ (Cmd::PeerServe | Cmd::Desktop { .. }) => {
            let desktop = match cmd {
                Cmd::Desktop { port } => Some(DesktopUi::Native(port)),
                _ => None,
            };
            serve_peer(api()?, o.peer_dir, desktop).await?;
            json!({"stopped":true})
        }
        Cmd::Dashboard { port } => {
            compute_client::ui::run(api()?, o.peer_dir, port).await?;
            json!({"closed":true})
        }
        Cmd::Put { file, wav_pcm } => {
            compute_client::consumer::put(&api()?, &o.peer_dir, &net::bounded_file(&file)?, wav_pcm)
                .await?
        }
        Cmd::ExportResults {
            job,
            directory,
            max_mib,
        } => {
            compute_client::result_archive::export(&api()?, &o.peer_dir, job, &directory, max_mib)
                .await?
        }
        Cmd::Get {
            sha256,
            out,
            attempt,
        } => {
            compute_client::consumer::receive(&api()?, &o.peer_dir, &sha256, &out, attempt).await?
        }
        Cmd::Catalog => api()?.get("/v1/catalog").await?,
        Cmd::Publish { review } => {
            api()?
                .post(
                    "/v1/catalog",
                    &net::load::<compute_protocol::crypto::Envelope>(&review)?,
                )
                .await?
        }
        Cmd::RevokeTemplate { name, version } => {
            ensure!(name_ok(&name), "invalid name");
            api()?
                .post(&format!("/v1/catalog/{name}/{version}/revoke"), &())
                .await?
        }
        Cmd::PublisherKeygen { secret, public } => {
            let k = generate_signing_key()?;
            net::private(&secret, hex::encode(k.to_bytes()))?;
            net::private(&public, hex::encode(k.verifying_key().to_bytes()))?;
            json!({"created":true})
        }
        Cmd::Review {
            template,
            key,
            image_key,
            private_registry,
            sbom,
            provenance,
            trusted_build,
            out,
        } => {
            let t: Template = net::load(&template)?;
            t.validate()?;
            let sb = net::bounded_file(&sbom)?;
            let pr = net::bounded_file(&provenance)?;
            ensure!(
                t.sbom_sha256 == digest(&sb) && t.provenance_sha256 == digest(&pr),
                "evidence digest mismatch"
            );
            let trusted: TrustedBuild = net::load(&trusted_build)?;
            validate_build_evidence(
                &t,
                &trusted,
                &serde_json::from_slice(&pr)?,
                &serde_json::from_slice(&sb)?,
            )?;
            let image_key = if private_registry {
                let local_key = image_key.canonicalize()?;
                ensure!(
                    local_key.is_file(),
                    "private registry requires a local Cosign public key file"
                );
                local_key
            } else {
                image_key
            };
            let k = image_key
                .to_str()
                .ok_or_else(|| anyhow::anyhow!("key path"))?;
            let mut trust_args = vec!["--key", k];
            if private_registry {
                trust_args.extend(["--offline", "--private-infrastructure"]);
            }
            let mut image_args = vec!["verify"];
            image_args.extend_from_slice(&trust_args);
            image_args.push(&t.image);
            checked("cosign", &image_args)?;
            attested(&t.image, &trust_args, "https://slsa.dev/provenance/v1", &pr)?;
            attested(&t.image, &trust_args, "spdxjson", &sb)?;
            checked(
                "trivy",
                &[
                    "image",
                    "--scanners",
                    "vuln",
                    "--severity",
                    "HIGH,CRITICAL",
                    "--exit-code",
                    "1",
                    &t.image,
                ],
            )?;
            let review = sign(&signing(&fs::read_to_string(key)?)?, "catalog", &t)?;
            net::private(&out, serde_json::to_vec_pretty(&review)?)?;
            json!({"reviewed":true})
        }
    };
    println!("{}", serde_json::to_string_pretty(&v)?);
    Ok(())
}

enum DesktopUi {
    Native(u16),
    Paired(compute_client::container_ui::WorkspacePortal),
}

async fn serve_peer(a: Api, dir: PathBuf, desktop: Option<DesktopUi>) -> Result<()> {
    let ui_api = a.clone();
    let me = a.peer_account().await?;
    let key = compute_protocol::crypto::verifying(
        me["dispatch_public"]
            .as_str()
            .ok_or_else(|| anyhow::anyhow!("dispatch key missing"))?,
    )?;
    let tenant = net::response_value(&me["tenant"])?;
    if matches!(desktop, Some(DesktopUi::Paired(_))) {
        compute_client::container_ui::check_account(&dir, tenant, &hex::encode(key.as_bytes()))?;
    }
    let signer = peer::identity(&dir)?;
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join("service.lock"))?;
    lock.try_lock()?;
    let peer_dir = dir.clone();
    Peer::run_service(&peer_dir, async move |ep| {
    let mut background = tokio::task::JoinSet::new();
    let publisher = ep.clone();
    background.spawn(peer::report_loop(
        a.clone(),
        dir.clone(),
        "/v1/consumer/transfer-source",
    ));
    let directory = dir.clone();
    let (registered, mut ready) = tokio::sync::watch::channel(false);
    background.spawn(async move {
        let mut written = None;
        let mut retry_log = compute_client::diagnostics::RetryLog::default();
        loop {
            let address = publisher.address();
            let presence = compute_protocol::peer::Presence {
                tenant,
                address: address.clone(),
                at: UtcInstant::now(),
            };
            let Ok(proof) = sign(&signer, "consumer-presence", &presence) else {
                break;
            };
            let presence = a.post::<Value>("/v1/consumer/peer", &proof).await;
            retry_log.observe("consumer_presence", &presence);
            if presence.is_ok()
                && written
                    .as_ref()
                    .is_none_or(|(current, _)| current != &address)
            {
                match compute_client::consumer::publish_input_address(&directory, &address) {
                    Ok(registration) => {
                        written = Some((address, registration));
                        registered.send_replace(true);
                        tracing::info!("input peer registration ready");
                    }
                    Err(error) => tracing::warn!(reason = compute_client::diagnostics::failure(&error), "local peer address update failed"),
                }
            }
            tokio::time::sleep(std::time::Duration::from_secs(10)).await;
        }
    });
        if let Some(desktop) = desktop {
        let ui_dir = dir.clone();

        tokio::select! {
            result = ep.serve(dir, key) => result?,
            result = async {
                tokio::time::timeout(std::time::Duration::from_secs(90), ready.wait_for(|&ok| ok)).await??;
            match desktop {
                DesktopUi::Native(port) => compute_client::ui::run(ui_api, ui_dir, port).await,
                        DesktopUi::Paired(portal) => portal.open(ui_api, ui_dir).await,
            }
            } => result?,
        }
    } else {
        ep.serve(dir, key).await?;
    }
    Ok(())
    }).await
}

#[cfg(test)]
mod build_review_tests {
    use super::*;
    #[test]
    fn build_identity_must_match_independent_inputs() {
        let t: Template = Template {
            kind: Kind::LineStats,
            version: 1,
            image: format!("registry/stats@sha256:{}", "a".repeat(64)),
            publisher: "review".into(),
            sbom_sha256: "b".repeat(64),
            provenance_sha256: "c".repeat(64),
            license: "Apache-2.0".into(),
            max: Resources {
                cpu_millis: 1000,
                ram_mib: 32,
                scratch_mib: 2,
                gpus: 0,
            },
            timeout_s: 2,
            output_bytes: 1024,
        };
        let trusted = TrustedBuild {
            image: t.image.clone(),
            builder_id: "https://build.example/test".into(),
            source_uri: "https://code.example/test.git".into(),
            git_commit: "d".repeat(40),
        };
        let sbom = json!({"spdxVersion":"SPDX-2.3","packages":[{"name":"stats"}]});
        let mut prov = json!({"runDetails":{"builder":{"id":trusted.builder_id}},"buildDefinition":{"resolvedDependencies":[{"uri":trusted.source_uri,"digest":{"gitCommit":trusted.git_commit}}]}});
        validate_build_evidence(&t, &trusted, &prov, &sbom).unwrap();
        assert!(validate_build_evidence(&t, &trusted, &prov, &json!({})).is_err());
        prov["buildDefinition"]["resolvedDependencies"][0]["digest"]["gitCommit"] =
            json!("e".repeat(40));
        assert!(validate_build_evidence(&t, &trusted, &prov, &sbom).is_err());
    }
}
