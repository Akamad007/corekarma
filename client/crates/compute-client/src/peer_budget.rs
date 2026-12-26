//! Local limits on authorized outbound artifact traffic, independent of job tariffs.
use crate::net;
use anyhow::{Result, ensure};
use compute_protocol::clock::UtcInstant;
use compute_protocol::peer::Permit;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, path::Path};
use uuid::Uuid;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Limits {
    bytes_per_hour: u64,
    grants_per_hour: u32,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            bytes_per_hour: 256 * 1024 * 1024,
            grants_per_hour: 512,
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Usage {
    #[serde(default)]
    last_second: i64,
    hour: i64,
    bytes: u64,
    grants: u32,
    spent: BTreeMap<Uuid, i64>,
}

impl Usage {
    fn reserve(&mut self, p: &Permit, now: UtcInstant, limits: &Limits) -> Result<()> {
        let hour = now.timestamp().div_euclid(3600);
        ensure!(
            hour >= self.hour && now.timestamp() >= self.last_second && p.expires > now,
            "grant expired or local clock regressed"
        );
        self.spent.retain(|_, until| *until >= now.timestamp());
        ensure!(
            !self.spent.contains_key(&p.transfer),
            "transfer grant already consumed"
        );
        if hour > self.hour {
            self.hour = hour;
            self.grants = 0;
            self.bytes = 0;
        }
        let new_bytes = self
            .bytes
            .checked_add(u64::from(p.bytes))
            .ok_or_else(|| anyhow::anyhow!("transfer counter overflow"))?;
        ensure!(
            new_bytes <= limits.bytes_per_hour
                && self.grants < limits.grants_per_hour
                && self.spent.len() < 4096,
            "local outbound transfer budget exhausted"
        );
        self.last_second = now.timestamp();
        self.bytes = new_bytes;
        self.grants += 1;
        self.spent.insert(p.transfer, p.expires.timestamp());
        Ok(())
    }
}

pub(crate) async fn reserve(
    dir: &Path,
    p: &Permit,
    envelope: &compute_protocol::crypto::Envelope,
    signer: &ed25519_dalek::SigningKey,
    deadline: tokio::time::Instant,
) -> Result<()> {
    let _lock = loop {
        super::peer::check_transfer_time(p, deadline)?;
        if let Some(lock) = super::peer::try_cache_lock(dir)? {
            break lock;
        }
        tokio::time::sleep_until(
            deadline.min(tokio::time::Instant::now() + std::time::Duration::from_millis(5)),
        )
        .await;
    };
    super::peer::authorize_input(dir, p)?;
    let config = dir.join("peer-limits.json");
    let limits: Limits = net::load_optional(&config)?.unwrap_or_default();
    let record = dir.join("peer-usage.json");
    let mut usage: Usage = net::load_optional(&record)?.unwrap_or_default();
    usage.reserve(p, UtcInstant::now(), &limits)?;
    // Reserve audit capacity and persist the signed grant before sending data.
    // A process crash can leave an unconfirmed start, never a completion proof.
    let starts = dir.join("transfer-started");
    fs::create_dir_all(&starts)?;
    let reports = dir.join("transfer-reports");
    fs::create_dir_all(&reports)?;
    let admissions = dir.join("transfer-admissions");
    fs::create_dir_all(&admissions)?;
    ensure!(
        super::peer::report_count(&admissions)? < super::peer::REPORT_LIMIT,
        "transfer admission spool full"
    );
    let pending = super::peer::report_count(&reports)?;
    ensure!(
        pending + super::peer::report_count(&starts)? < super::peer::REPORT_LIMIT,
        "audit spool full"
    );
    net::private(
        &starts.join(p.transfer.to_string()),
        serde_json::to_vec(envelope)?,
    )?;
    fs::File::open(&starts)?.sync_all()?;
    let staged = dir.join(format!("usage-{}.tmp", Uuid::new_v4()));
    net::private(&staged, serde_json::to_vec(&usage)?)?;
    fs::rename(staged, record)?;
    fs::File::open(dir)?.sync_all()?;
    super::peer::check_transfer_time(p, deadline)?;
    let admission = compute_protocol::peer::SourceReport {
        permit: envelope.clone(),
        source: compute_protocol::crypto::sign(signer, "peer-admitted", p)?,
    };
    let staged = dir.join(format!("report-{}.tmp", Uuid::new_v4()));
    net::private(&staged, serde_json::to_vec(&admission)?)?;
    fs::rename(staged, admissions.join(p.transfer.to_string()))?;
    fs::File::open(&admissions)?.sync_all()?;
    Ok(())
}

pub fn status(dir: &Path) -> Result<serde_json::Value> {
    let _lock = super::peer::cache_lock(dir)?;
    let state = dir.join("peer-usage.json");
    let config = dir.join("peer-limits.json");
    let limits: Limits = net::load_optional(&config)?.unwrap_or_default();
    let usage: Usage = net::load_optional(&state)?.unwrap_or_default();
    let current = usage.hour == UtcInstant::now().timestamp().div_euclid(3600);
    let reports = dir.join("transfer-reports");
    let pending = if reports.exists() {
        fs::read_dir(reports)?.count()
    } else {
        0
    };
    let starts = dir.join("transfer-started");
    let unconfirmed =
        match fs::read_dir(&starts) {
            Ok(mut entries) => entries.try_fold(0usize, |count, item| {
                item.map(|entry| {
                    count
                        + usize::from(entry.file_name().to_str().is_some_and(|s| {
                            Uuid::parse_str(s).is_ok_and(|id| id.to_string() == s)
                        }))
                })
            })?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => 0,
            Err(e) => return Err(e.into()),
        };
    Ok(
        serde_json::json!({"input_receivers":super::peer::input_trust_status(dir),"outbound_limits":limits,"hourly_reserved_bytes":if current {usage.bytes}else{0},
        "hourly_reserved_grants":if current {usage.grants}else{0},"admission_reports_pending":super::peer::report_count(&dir.join("transfer-admissions"))?,"source_reports_pending":pending,"source_transfers_unconfirmed":unconfirmed,
        "last_outbound_reservation_unix":(usage.last_second!=0).then_some(usage.last_second)}),
    )
}
