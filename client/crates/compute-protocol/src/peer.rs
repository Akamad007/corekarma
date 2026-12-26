use crate::clock::UtcInstant;
use crate::crypto::Envelope;
use crate::domain::{MAX_BLOB, hash_ok};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;
use uuid::Uuid;

pub const RESULT_RETENTION_BATCH: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResultRetentionKey {
    pub tenant: Uuid,
    pub sha256: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Address {
    pub id: String,
    pub direct: Vec<SocketAddr>,
}
impl Address {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            hash_ok(&self.id)
                && self.direct.len() <= 16
                && self
                    .direct
                    .iter()
                    .all(|s| s.port() != 0 && !s.ip().is_unspecified() && !s.ip().is_multicast()),
            "invalid peer identity or candidates"
        );
        Ok(())
    }
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Content {
    Input,
    EncryptedResult,
}
impl Content {
    pub fn directory(self) -> &'static str {
        match self {
            Self::Input => "input",
            Self::EncryptedResult => "result",
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Permit {
    pub transfer: Uuid,
    pub result_recipient: String,
    pub source: String,
    pub receiver: String,
    pub tenant: Uuid,
    pub attempt: Uuid,
    pub fence: i64,
    pub content: Content,
    pub sha256: String,
    pub bytes: u32,
    pub expires: UtcInstant,
}
impl Permit {
    pub fn authorize(&self, source: &str, receiver: &str, now: UtcInstant) -> Result<()> {
        ensure!(
            self.source == source
                && self.receiver == receiver
                && hash_ok(&self.sha256)
                && (self.bytes as usize) <= MAX_BLOB
                && self.fence > 0
                && self.expires > now
                && self.expires - now <= time::Duration::seconds(65),
            "peer permit rejected"
        );
        Ok(())
    }

    pub fn verify_source(&self, witness: &Envelope) -> Result<Option<ResultSegment>> {
        self.verify_witness(witness, &self.source, "peer-served", RESULT_SEGMENT_SENT)
    }

    pub fn verify_receipt(&self, witness: &Envelope) -> Result<Option<ResultSegment>> {
        self.verify_witness(witness, &self.receiver, "received", RESULT_SEGMENT_RECEIVED)
    }

    fn verify_witness(
        &self,
        witness: &Envelope,
        peer: &str,
        legacy: &str,
        detailed: &str,
    ) -> Result<Option<ResultSegment>> {
        use crate::crypto::{verify, verifying};
        let key = verifying(peer)?;
        if witness.purpose == legacy {
            let signed: Permit = verify(&key, legacy, witness)?;
            ensure!(*self == signed, "transfer witness does not match permit");
            return Ok(None);
        }
        let segment: ResultSegment = verify(&key, detailed, witness)?;
        ensure!(
            *self == segment.permit,
            "transfer segment does not match permit"
        );
        segment.validate()?;
        Ok(Some(segment))
    }
}

pub const RESULT_CHUNK_BYTES: usize = 64 * 1024;
pub const RESULT_SEGMENT_SENT: &str = "peer-result-segment-sent-v1";
pub const RESULT_SEGMENT_RECEIVED: &str = "peer-result-segment-received-v1";

/// Evidence for the ciphertext suffix sent under one permit after prefix verification.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResultSegment {
    pub permit: Permit,
    pub offset: u32,
    pub prefix_sha256: String,
    pub suffix_sha256: String,
}

impl ResultSegment {
    fn validate(&self) -> Result<()> {
        use crate::domain::digest;
        let p = &self.permit;
        ensure!(
            p.content == Content::EncryptedResult
                && p.bytes > 0
                && p.bytes as usize <= MAX_BLOB
                && hash_ok(&p.sha256)
                && self.offset <= p.bytes
                && (self.offset == p.bytes
                    || (self.offset as usize).is_multiple_of(RESULT_CHUNK_BYTES))
                && hash_ok(&self.prefix_sha256)
                && hash_ok(&self.suffix_sha256),
            "invalid result segment"
        );
        if self.offset == 0 {
            ensure!(
                self.prefix_sha256 == digest(b"") && self.suffix_sha256 == p.sha256,
                "entire result does not match permit"
            );
        } else if self.offset == p.bytes {
            ensure!(
                self.prefix_sha256 == p.sha256 && self.suffix_sha256 == digest(b""),
                "completed checkpoint does not match permit"
            );
        }
        Ok(())
    }
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ticket {
    pub peer: Address,
    pub permit: Envelope,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputRecord {
    pub sha256: String,
    pub bytes: u32,
    pub peer: Address,
    pub recipient: String,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResultRequest {
    pub attempt: Option<Uuid>,
    pub authorization: Envelope,
}
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResultRead {
    pub attempt: Option<Uuid>,
    pub tenant: Uuid,
    pub result_sha256: String,
    pub receiver: String,
    pub expires: UtcInstant,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub direct: Vec<SocketAddr>,
}

/// Short-lived, server-authorized invitation to connect to the result receiver.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResultRendezvous {
    pub receiver: Address,
    pub permit: Envelope,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Delivery {
    pub ticket: Ticket,
    pub input_sha256: String,
    pub template: String,
    pub parameters: crate::domain::Parameters,
    pub job: Uuid,
    pub task: Uuid,
}
impl Delivery {
    /// Bind the consumer's local recomputation to the immutable dispatch.
    pub fn verify_dispatch(
        &self,
        server: &ed25519_dalek::VerifyingKey,
        authorization: &Envelope,
        read: &ResultRead,
        recipient: &str,
        now: UtcInstant,
    ) -> Result<crate::domain::Manifest> {
        let manifest: crate::domain::Manifest =
            crate::crypto::verify(server, "dispatch", authorization)?;
        let permit: Permit = crate::crypto::verify(server, "peer-read", &self.ticket.permit)?;
        permit.authorize(&self.ticket.peer.id, &read.receiver, now)?;
        ensure!(
            read.tenant == manifest.tenant
                && read.attempt.is_none_or(|id| id == manifest.attempt)
                && permit.tenant == manifest.tenant
                && permit.attempt == manifest.attempt
                && permit.fence == manifest.fence
                && permit.content == Content::EncryptedResult
                && permit.sha256 == read.result_sha256
                && permit.expires <= read.expires
                && permit.bytes > 0
                && permit.bytes <= manifest.max_output_bytes
                && permit.result_recipient == manifest.result_recipient
                && manifest.result_recipient == recipient,
            "result grant differs from dispatch or requested recipient"
        );
        ensure!(
            self.job == manifest.job
                && self.task == manifest.task
                && self.input_sha256 == manifest.shard.input_sha256
                && self.template == manifest.template.kind.id()
                && self.parameters == manifest.shard.parameters
                && manifest.shard.parameters.kind() == manifest.template.kind
                && manifest.shard.parameters.valid(),
            "result validation contract differs from dispatch"
        );
        Ok(manifest)
    }
}

/// Each signer confirms the same permit and, when supported, the same ciphertext suffix.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransferProof {
    pub permit: Envelope,
    pub source: Envelope,
    pub receipt: Envelope,
}
impl TransferProof {
    pub fn verify(&self, server: &ed25519_dalek::VerifyingKey) -> Result<Permit> {
        let p: Permit = crate::crypto::verify(server, "peer-read", &self.permit)?;
        ensure!(
            p.verify_source(&self.source)? == p.verify_receipt(&self.receipt)?,
            "transfer evidence does not match"
        );
        Ok(p)
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceReport {
    pub permit: Envelope,
    pub source: Envelope,
}

/// Returned after the coordinator commits the exact source proof.
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SourceReportAck {
    pub recorded: Uuid,
    pub purpose: String,
    pub signature: String,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Presence {
    pub tenant: Uuid,
    pub address: Address,
    pub at: UtcInstant,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ValidationFailure {
    DecryptionFailed,
    OriginalUnavailable,
    OutputMismatch,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rejection {
    pub transfer: Uuid,
    pub attempt: Uuid,
    pub failure: ValidationFailure,
}
