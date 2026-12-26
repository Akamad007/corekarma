use anyhow::Result;
use compute_client::peer::{self, Peer};
use compute_protocol::{
    clock::UtcInstant,
    crypto::{generate_signing_key, sign},
    domain::digest,
    peer::*,
};
use std::{fs::Permissions, os::unix::fs::PermissionsExt};
use time::Duration;
use uuid::Uuid;

#[test]
fn decrypts_previous_age_result_with_the_existing_identity() -> Result<()> {
    // Public fixture generated for this test with age 0.11.5. Never use this identity for real outputs.
    let identity = "AGE-SECRET-KEY-1V2LLP50W4QTNY05N222AKWRYHJVKY48GKHNKZ0WWGG06M2RW7AAQGXV46N"; // gitleaks:allow
    let ciphertext = hex::decode(concat!(
        "6167652d656e6372797074696f6e2e6f72672f76310a2d3e205832353531392051613659",
        "4b6b334b3370476163486f4a2f75385873347a59614d70494c7579364536473777376461",
        "5458730a4677307736454a3331776263734f62434c6132575567422f764d6a754b426463",
        "786f794752544253545a670a2d3e20612d2d67726561736520222a4f714545205a612048",
        "353932750a617035317259475743786b532f5741566579456471346461676d544a615164",
        "720a2d2d2d205536746f6d4a5034703552706e69396d7a4f7669774c62754c2f4c777657",
        "43333649514979376f676741450aad2ef637a3804104cd75b56307236a20b64d13f1577d",
        "735769949d9158cf8c7e2b54685349aa8854ad0fc4956cd6160f478a57158ee18d55c230",
        "9f2a38743becf0bd",
    ))?;
    let dir = tempfile::Builder::new()
        .permissions(Permissions::from_mode(0o700))
        .tempdir()?;
    compute_client::net::private(&dir.path().join("recipient.key"), identity)?;
    assert_eq!(
        peer::decrypt(dir.path(), &ciphertext)?,
        b"compute-pool legacy peer output v1"
    );
    Ok(())
}

/// Two real QUIC endpoints and a third unrelated receiver. Uses loopback only.
#[tokio::test]
#[ignore = "requires UDP loopback: POOL_PEER_BIND=127.0.0.1:0 POOL_ALLOWED_PRIVATE_PEERS=127.0.0.1"]
async fn encrypted_delivery_requires_grant_and_recipient_key() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let provider = tmp.path().join("provider");
    let consumer = tmp.path().join("consumer");
    peer::init(&provider)?;
    peer::init(&consumer)?;
    let tenant = Uuid::new_v4();
    let clear = b"private output: alpha beta";
    let encrypted = peer::encrypt(&peer::recipient(&consumer)?, clear)?;
    assert!(!encrypted.windows(clear.len()).any(|w| w == clear));
    assert!(peer::decrypt(&provider, &encrypted).is_err());
    let hash = peer::save(&provider, tenant, Content::EncryptedResult, &encrypted)?;
    let server = generate_signing_key()?;
    let source = Peer::open(Some(&provider)).await?;
    let receiver_dir = tmp.path().join("receiver");
    peer::init(&receiver_dir)?;
    let receiver = Peer::open(Some(&receiver_dir)).await?;
    let receiver_key = receiver_dir.join("peer.pub");
    let stranger = Peer::open(None).await?;
    let source_addr = source.address();
    let request = Permit {
        transfer: Uuid::new_v4(),
        result_recipient: peer::recipient(&consumer)?,
        source: source_addr.id.clone(),
        receiver: receiver.address().id,
        tenant,
        attempt: Uuid::new_v4(),
        fence: 1,
        content: Content::EncryptedResult,
        sha256: hash.clone(),
        bytes: encrypted.len() as u32,
        expires: UtcInstant::now() + Duration::seconds(40),
    };
    let ticket = Ticket {
        peer: source_addr.clone(),
        permit: sign(&server, "peer-read", &request)?,
    };
    let key = server.verifying_key();
    let serving = source.clone();
    let output_dir = provider.clone();
    let task = tokio::spawn(async move { serving.serve(output_dir, key).await });
    let (_, actual, proof) = receiver.fetch(&ticket, &key).await?;
    let received = proof.verify(&key)?;
    let mut wrong = proof.clone();
    wrong.source = receiver.receipt(&received)?;
    assert!(wrong.verify(&key).is_err());
    let mut changed = received.clone();
    changed.fence += 1;
    wrong.receipt = receiver.receipt(&changed)?;
    wrong.source = proof.source.clone();
    assert!(wrong.verify(&key).is_err());
    assert_eq!(digest(&actual), hash);
    assert_eq!(peer::decrypt(&consumer, &actual)?, clear);
    assert!(
        receiver.fetch(&ticket, &key).await.is_err(),
        "single grant cannot consume bandwidth twice"
    );
    assert!(stranger.fetch(&ticket, &key).await.is_err());
    let mut wrong = request.clone();
    wrong.tenant = Uuid::new_v4();
    let bad = Ticket {
        peer: source_addr.clone(),
        permit: sign(&server, "peer-read", &wrong)?,
    };
    assert!(receiver.fetch(&bad, &key).await.is_err());
    let limits = provider.join("peer-limits.json");
    std::os::unix::fs::symlink("missing-settings-file", &limits)?;
    let mut next = request.clone();
    next.transfer = Uuid::new_v4();
    let result_ticket = |permit: &Permit| -> Result<_> {
        Ok(Ticket {
            peer: source_addr.clone(),
            permit: sign(&server, "peer-read", permit)?,
        })
    };
    assert!(receiver.fetch(&result_ticket(&next)?, &key).await.is_err());
    assert!(limits.is_symlink());
    std::fs::remove_file(&limits)?;
    std::fs::write(
        limits,
        serde_json::to_vec(&serde_json::json!({
            "bytes_per_hour": 2 * encrypted.len(),
            "grants_per_hour": 2,
        }))?,
    )?;
    assert_eq!(
        receiver.fetch(&result_ticket(&next)?, &key).await?.1,
        encrypted
    );
    next.transfer = Uuid::new_v4();
    assert!(receiver.fetch(&result_ticket(&next)?, &key).await.is_err());

    let input_dir = consumer.clone();
    let input_sha = peer::save(&consumer, tenant, Content::Input, b"science")?;
    let origin = Peer::open(Some(&consumer)).await?;
    let service = origin.clone();
    let input_task = tokio::spawn(async move { service.serve(input_dir, key).await });
    let mut permit = request.clone();
    permit.source = origin.address().id;
    permit.content = Content::Input;
    permit.bytes = 7;
    permit.sha256 = input_sha;
    let grant = |p: &Permit| -> Result<_> {
        Ok(Ticket {
            peer: origin.address(),
            permit: sign(&server, "peer-read", p)?,
        })
    };
    // Production peers only serve results. A signed input permit cannot enable
    // direct input delivery, even if the local peer has granted trust.
    assert!(receiver.fetch(&grant(&permit)?, &key).await.is_err());
    peer::configure_input_receivers(&consumer, std::slice::from_ref(&receiver_key), false)?;
    assert!(receiver.fetch(&grant(&permit)?, &key).await.is_err());
    peer::configure_input_receivers(&consumer, &[], true)?;
    assert!(receiver.fetch(&grant(&permit)?, &key).await.is_err());
    input_task.abort();
    origin.ep.close().await;
    let mut expired = request;
    expired.expires = UtcInstant::now() - Duration::seconds(1);
    let bad = Ticket {
        peer: source_addr,
        permit: sign(&server, "peer-read", &expired)?,
    };
    assert!(receiver.fetch(&bad, &key).await.is_err());
    task.abort();
    source.ep.close().await;
    Ok(())
}
