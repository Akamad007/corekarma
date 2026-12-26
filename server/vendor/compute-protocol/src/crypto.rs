use crate::domain::digest;
use anyhow::{Context, Result, ensure};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use zeroize::Zeroizing;

pub fn generate_signing_key() -> Result<SigningKey> {
    let mut seed = Zeroizing::new([0; 32]);
    getrandom::fill(seed.as_mut()).context("read signing-key entropy from the operating system")?;
    Ok(SigningKey::from_bytes(&seed))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Envelope {
    pub kid: String,
    pub purpose: String,
    pub payload: String,
    pub signature: String,
}
fn message(purpose: &str, kid: &str, body: &str) -> Result<Vec<u8>> {
    Ok(serde_jcs::to_vec(&("compute-pool/v1", purpose, kid, body))?)
}
pub fn sign<T: Serialize>(key: &SigningKey, purpose: &str, data: &T) -> Result<Envelope> {
    let kid = digest(key.verifying_key().as_bytes());
    let payload = String::from_utf8(serde_jcs::to_vec(data)?)?;
    let signature = hex::encode(key.sign(&message(purpose, &kid, &payload)?).to_bytes());
    Ok(Envelope {
        kid,
        purpose: purpose.into(),
        payload,
        signature,
    })
}
pub fn verify<T: Serialize + DeserializeOwned>(
    key: &VerifyingKey,
    purpose: &str,
    e: &Envelope,
) -> Result<T> {
    ensure!(
        e.kid == digest(key.as_bytes()) && e.purpose == purpose,
        "unexpected key or signature scope"
    );
    // The database compares envelope values for grant replay and idempotency.
    // Accept only the fixed-width lower-case encoding emitted by sign().
    ensure!(
        e.signature.len() == Signature::BYTE_SIZE * 2
            && e.signature
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
        "noncanonical signature encoding"
    );
    let mut bytes = [0; Signature::BYTE_SIZE];
    hex::decode_to_slice(&e.signature, &mut bytes)?;
    let sig = Signature::from_bytes(&bytes);
    key.verify_strict(&message(purpose, &e.kid, &e.payload)?, &sig)?;
    let val: T = serde_json::from_str(&e.payload)?;
    ensure!(
        serde_jcs::to_vec(&val)? == e.payload.as_bytes(),
        "noncanonical payload"
    );
    Ok(val)
}
pub fn signing(s: &str) -> Result<SigningKey> {
    Ok(SigningKey::from_bytes(
        &hex::decode(s.trim())?
            .try_into()
            .map_err(|_| anyhow::anyhow!("key length"))?,
    ))
}
pub fn verifying(s: &str) -> Result<VerifyingKey> {
    Ok(VerifyingKey::from_bytes(
        &hex::decode(s.trim())?
            .try_into()
            .map_err(|_| anyhow::anyhow!("public key length"))?,
    )?)
}
