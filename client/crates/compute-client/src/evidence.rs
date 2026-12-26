//! Verify a trace page against public keys obtained through trusted channels.
use anyhow::{Context, Result, ensure};
use compute_protocol::{
    clock::UtcInstant,
    crypto::{Envelope, verify, verifying},
    domain::{Manifest, Template, digest, hash_ok, workload_name},
    peer::{Content, Permit, TransferProof},
    wire::{CpuSettlement, ExecutionRecord, RESULT_LOSS_PURPOSE, TerminationRecord},
};
use ed25519_dalek::VerifyingKey;
use serde_json::{Value, json};
use uuid::Uuid;

fn envelope(v: &Value) -> Result<Envelope> {
    Ok(serde_json::from_value(v.clone())?)
}

pub fn check(
    page: &Value,
    server: &VerifyingKey,
    publisher: &VerifyingKey,
    supervisor: &VerifyingKey,
    consumer: &VerifyingKey,
) -> Result<Value> {
    let evidence = page["evidence"].as_array().context("missing evidence")?;
    let mut kinds = std::collections::BTreeSet::new();
    for entry in evidence {
        ensure!(
            kinds.insert(entry["kind"].as_str().context("missing evidence kind")?),
            "duplicate evidence kind"
        );
    }
    let record = |kind: &str| {
        evidence
            .iter()
            .find(|e| e["kind"] == kind)
            .map(|e| &e["evidence"])
    };
    let dispatch = record("dispatch").context("missing signed dispatch")?;
    let m: Manifest = verify(server, "dispatch", &envelope(&dispatch["authorization"])?)?;
    let template: Template = verify(
        publisher,
        "catalog",
        &envelope(&dispatch["publisher_review"])?,
    )?;
    ensure!(
        m.template == template
            && page["summary"]["attempt"] == json!(m.attempt)
            && page["summary"]["fence"] == m.fence
            && page["summary"]["node"] == json!(m.node)
            && page["summary"]["job"] == json!(m.job)
            && page["summary"]["task"] == json!(m.task),
        "dispatch scope mismatch"
    );
    ensure!(
        page["summary"]["tariff"] == serde_json::to_value(&m.quote)?
            && page["summary"]["execution_public"] == hex::encode(supervisor.to_bytes()),
        "displayed tariff or supervisor identity mismatch"
    );
    let execution = record("execution")
        .map(|e| verify::<ExecutionRecord>(supervisor, "supervisor-execution-v1", &envelope(e)?))
        .transpose()?;
    if let Some(e) = &execution {
        ensure!(
            e.manifest_sha256 == digest(&serde_jcs::to_vec(&m)?)
                && e.finish.attempt == m.attempt
                && e.finish.fence == m.fence
                && page["summary"]["cpu_usage_us"] == e.finish.cpu_us,
            "execution scope mismatch"
        );
        e.finish.validate_gpu(&m)?;
        if e.finish.gpu.is_none() {
            compute_protocol::usage::accepted_charge(&m, e.finish.cpu_us, 0)?;
        }
    } else {
        ensure!(
            page["summary"]["cpu_usage_us"].is_null(),
            "CPU usage without signed execution"
        );
    }
    let stopped = record("termination")
        .map(|e| {
            let proof = envelope(e)?;
            let purpose = match proof.purpose.as_str() {
                compute_protocol::capacity::REJECTED_PURPOSE
                | compute_protocol::gpu_memory::DEFERRED_PURPOSE => proof.purpose.as_str(),
                _ => "supervisor-terminated-v1",
            };
            ensure!(
                purpose != compute_protocol::gpu_memory::DEFERRED_PURPOSE
                    || (m.resources.gpus == 1 && m.gpu_uuids.len() == 1),
                "GPU deferral scope mismatch"
            );
            verify::<TerminationRecord>(supervisor, purpose, &proof)
        })
        .transpose()?;
    if let Some(r) = &stopped {
        ensure!(
            r == &TerminationRecord::for_manifest(&m)?,
            "termination scope mismatch"
        );
    }
    let mut reports = page["events"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|event| {
            matches!(
                event["kind"].as_str(),
                Some("result.lost" | "result.copy_lost")
            )
        });
    let loss = reports.next();
    ensure!(reports.next().is_none(), "duplicate result loss evidence");
    if let Some(event) = loss {
        let signed: ExecutionRecord = verify(
            supervisor,
            RESULT_LOSS_PURPOSE,
            &envelope(&event["details"]["proof"])?,
        )?;
        let finish = &signed.finish;
        finish.validate_gpu(&m)?;
        ensure!(
            event["details"]["task"] == json!(m.task)
                && signed.manifest_sha256 == digest(&serde_jcs::to_vec(&m)?)
                && finish.attempt == m.attempt
                && finish.fence == m.fence
                && finish.cgroup == workload_name(m.node, m.attempt)
                && hash_ok(&finish.output_sha256)
                && finish.output_bytes > 0
                && finish.output_bytes <= m.max_output_bytes
                && finish.cpu_us >= 0,
            "result loss scope mismatch"
        );
        if let Some(execution) = &execution {
            ensure!(
                serde_jcs::to_vec(execution)? == serde_jcs::to_vec(&signed)?,
                "result loss differs from recorded execution"
            );
        }
    }
    if m.protocol >= 4 && page["summary"]["status"] == "terminated" {
        ensure!(
            stopped.is_some() || execution.is_some() || loss.is_some(),
            "missing supervisor termination evidence"
        );
    }
    let validated = record("validation")
        .map(|e| verify::<Permit>(consumer, "validated-result", &envelope(e)?))
        .transpose()?;
    if let Some(event) = loss {
        ensure!(
            (event["kind"] == "result.copy_lost") == validated.is_some(),
            "result loss and acceptance disagree"
        );
    }
    if let Some(v) = &validated {
        let f = &execution
            .as_ref()
            .context("validation without execution")?
            .finish;
        ensure!(
            v.attempt == m.attempt
                && v.tenant == m.tenant
                && v.fence == m.fence
                && v.sha256 == f.output_sha256
                && v.bytes == f.output_bytes
                && v.result_recipient == m.result_recipient
                && v.content == Content::EncryptedResult,
            "validation scope mismatch"
        );
    }
    let mut confirmed = Vec::<Uuid>::new();
    let mut result_segments = Vec::<Value>::new();
    let mut admitted = Vec::<Uuid>::new();
    let mut outside_grant = Vec::<Uuid>::new();
    let mut transfers = std::collections::BTreeSet::new();
    for t in page["transfers"]
        .as_array()
        .context("missing transfer page")?
    {
        let grant = envelope(&t["permit"])?;
        let p: Permit = verify(server, "peer-read", &grant)?;
        ensure!(
            transfers.insert(p.transfer)
                && json!(p.transfer) == t["id"]
                && t["attempt"] == json!(m.attempt)
                && t["kind"] == json!(p.content)
                && p.attempt == m.attempt
                && p.tenant == m.tenant
                && p.fence == m.fence
                && p.result_recipient == m.result_recipient,
            "transfer scope mismatch"
        );
        match p.content {
            Content::Input => ensure!(p.sha256 == m.shard.input_sha256, "unexpected input"),
            Content::EncryptedResult => {
                let f = &execution
                    .as_ref()
                    .context("output without execution")?
                    .finish;
                ensure!(
                    p.sha256 == f.output_sha256 && p.bytes == f.output_bytes,
                    "unexpected output"
                );
            }
        }
        let admission = &t["source_admission"];
        if !admission.is_null() {
            let signed: Permit = verify(
                &verifying(&p.source)?,
                "peer-admitted",
                &envelope(&admission["proof"])?,
            )?;
            ensure!(
                p == signed && admission["transfer"] == json!(p.transfer),
                "admission scope mismatch"
            );
            serde_json::from_value::<UtcInstant>(admission["observed_at"].clone())?;
            admitted.push(p.transfer);
        }
        let report = &t["source_report"];
        if !report.is_null() {
            p.verify_source(&envelope(&report["proof"])?)?;
            ensure!(
                report["transfer"] == json!(p.transfer),
                "source evidence scope mismatch"
            );
            serde_json::from_value::<UtcInstant>(report["observed_at"].clone())?;
        }
        if validated.as_ref().is_some_and(|v| v.transfer == p.transfer) {
            let confirmation = &t["confirmation"];
            let accepted = &page["accepted_delivery"];
            ensure!(
                !confirmation.is_null()
                    && confirmation["observed_at"] == accepted["observed_at"]
                    && confirmation["source_proof"] == accepted["source"]
                    && confirmation["receiver_proof"] == accepted["receipt"],
                "winning transfer receipts disagree"
            );
        }
        if !t["confirmation"].is_null() {
            let confirmation = &t["confirmation"];
            let proof = TransferProof {
                permit: grant,
                source: envelope(&confirmation["source_proof"])?,
                receipt: envelope(&confirmation["receiver_proof"])?,
            };
            proof.verify(server)?;
            ensure!(
                confirmation["transfer"] == json!(p.transfer)
                    && (report.is_null() || report["proof"] == confirmation["source_proof"]),
                "conflicting transfer evidence"
            );
            if let Some(segment) = p.verify_receipt(&proof.receipt)? {
                result_segments.push(json!({
                    "transfer":p.transfer,
                    "resumed_bytes":segment.offset,
                    "transferred_bytes":p.bytes-segment.offset,
                    "prefix_sha256":segment.prefix_sha256,
                    "suffix_sha256":segment.suffix_sha256,
                }));
            }
            let observed = serde_json::from_value(t["confirmation"]["observed_at"].clone())?;
            if observed >= p.expires {
                outside_grant.push(p.transfer);
            } else {
                p.authorize(&p.source, &p.receiver, observed)?;
                confirmed.push(p.transfer);
            }
        }
        if !t["validation_failure"].is_null() {
            let r: compute_protocol::peer::Rejection = verify(
                consumer,
                "validation-rejected",
                &envelope(&t["validation_failure"]["proof"])?,
            )?;
            ensure!(
                r.transfer == p.transfer && r.attempt == m.attempt,
                "rejection scope mismatch"
            );
            ensure!(
                validated.as_ref().is_none_or(|v| v.transfer != r.transfer),
                "accepted transfer also rejected"
            );
        }
    }
    ensure!(
        (page["summary"]["status"] == "accepted") == validated.is_some(),
        "accepted state and consumer evidence disagree"
    );
    ensure!(
        page["accepted_delivery"].is_null() == validated.is_none(),
        "unexpected or missing accepted delivery"
    );
    if let Some(expected) = &validated {
        let winning = &page["accepted_delivery"];
        let proof = TransferProof {
            permit: envelope(&winning["permit"])?,
            source: envelope(&winning["source"])?,
            receipt: envelope(&winning["receipt"])?,
        };
        let permit = proof.verify(server)?;
        ensure!(
            &permit == expected,
            "winning transfer differs from consumer acceptance"
        );
        permit.authorize(
            &permit.source,
            &permit.receiver,
            serde_json::from_value(winning["observed_at"].clone())?,
        )?;
    }
    let needs_carry = (m.quote.meter == "cpu-v2" || m.quote.is_cpu_minimum())
        && m.quote.asset != "owner"
        && validated.is_some();
    ensure!(
        record("cpu-settlement").is_some() == needs_carry,
        "unexpected or missing settlement evidence"
    );
    if m.quote.asset == "owner" {
        ensure!(
            page["summary"]["hold"].is_null()
                && page["summary"]["charge"].is_null()
                && page["summary"]["asset"].is_null(),
            "unexpected owner charge"
        );
    } else if validated.is_some() || page["summary"]["hold"] == "settled" {
        ensure!(
            validated.is_some() && page["summary"]["hold"] == "settled",
            "settlement and acceptance disagree"
        );
        let execution = execution.as_ref().context("settlement without execution")?;
        let cpu_us = execution.finish.cpu_us;
        let charge = if needs_carry {
            let proof: CpuSettlement = verify(
                server,
                "cpu-settlement-v2",
                &envelope(record("cpu-settlement").context("missing settlement")?)?,
            )?;
            let (amount, remainder) =
                compute_protocol::usage::accepted_charge(&m, cpu_us, proof.carry_in)?;
            ensure!(
                proof.manifest_sha256 == execution.manifest_sha256
                    && proof.cpu_us == cpu_us
                    && page["summary"]["provider_account"] == json!(proof.provider)
                    && proof.provider != m.tenant
                    && proof.charge == amount
                    && proof.carry_out == remainder,
                "settlement receipt mismatch"
            );
            amount
        } else {
            compute_protocol::usage::accepted_charge(&m, cpu_us, 0)?.0
        };
        ensure!(
            page["summary"]["asset"] == m.quote.asset
                && page["summary"]["charge"] == charge
                && charge <= m.quote.budget
                && charge <= m.maximum()?,
            "charge differs from accepted tariff"
        );
    } else {
        ensure!(
            matches!(page["summary"]["hold"].as_str(), Some("held" | "released"))
                && page["summary"]["asset"] == m.quote.asset
                && page["summary"]["charge"] == 0,
            "unaccepted attempt has an invalid hold or charge"
        );
    }
    Ok(
        json!({"attempt":m.attempt,"gpu":execution.as_ref().and_then(|e|e.finish.gpu.as_ref()),"dispatch_and_publisher_verified":true,"supervisor_signed_execution":execution.is_some(),"supervisor_confirmed_stop":stopped.is_some(),"supervisor_reported_result_loss":loss.is_some(),"consumer_signed_acceptance":validated.is_some(),"source_admissions_on_page":admitted,"confirmed_transfers_on_page":confirmed,"result_segments_on_page":result_segments,"outside_grant_transfers_on_page":outside_grant,"validated_transfer":validated.map(|p|p.transfer),"next_after":page["next_after"]}),
    )
}
