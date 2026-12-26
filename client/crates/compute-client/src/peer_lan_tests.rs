//! Process-separated fixtures for scripts/test-peer-lan-netns.sh.
use super::*;
use compute_protocol::crypto::{generate_signing_key, sign, verifying};
use rand::RngCore;
use serde::{Serialize, de::DeserializeOwned};

// Only coordinator metadata crosses the fixture directory. The result crosses QUIC.
fn publish<T: Serialize>(path: &Path, record: &T) -> Result<()> {
    let temp = path.with_extension("pending");
    fs::write(&temp, serde_json::to_vec(record)?)?;
    fs::rename(temp, path)?;
    Ok(())
}

async fn read_record<T: DeserializeOwned>(path: &Path) -> Result<T> {
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            match fs::read(path) {
                Ok(bytes) => return Ok(serde_json::from_slice(&bytes)?),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    tokio::time::sleep(Duration::from_millis(40)).await;
                }
                Err(e) => return Err(e.into()),
            }
        }
    })
    .await
    .with_context(|| format!("timed out waiting for {}", path.display()))?
}

#[tokio::test]
#[ignore = "source role for scripts/test-peer-lan-netns.sh"]
async fn send_result() -> Result<()> {
    let root = PathBuf::from(env::var("POOL_NETNS_FIXTURE")?);
    let dir = root.join("provider");
    init(&dir)?;
    let (recipient, receiver): (String, String) = read_record(&root.join("receiver.json")).await?;
    let server = generate_signing_key()?;
    let key = server.verifying_key();
    let tenant = Uuid::new_v4();
    let mut clear = vec![0; RESULT_CHUNK_BYTES + 17];
    rand::rngs::OsRng.fill_bytes(&mut clear);
    let encrypted = encrypt(&recipient, &clear)?;
    let sha256 = save(&dir, tenant, Content::EncryptedResult, &encrypted)?;
    Peer::with_endpoint(Some(&dir), async |source| {
        let address = source.address();
        let mapped: SocketAddr = env::var("POOL_PEER_ADVERTISE")?.parse()?;
        assert_eq!(address.direct, vec![mapped]);
        let permit = Permit {
            transfer: Uuid::new_v4(),
            result_recipient: recipient,
            source: address.id.clone(),
            receiver,
            tenant,
            attempt: Uuid::new_v4(),
            fence: 1,
            content: Content::EncryptedResult,
            sha256,
            bytes: encrypted.len().try_into()?,
            expires: UtcInstant::now() + time::Duration::seconds(40),
        };
        let ticket = Ticket {
            permit: sign(&server, "peer-read", &permit)?,
            peer: address,
        };
        publish(
            &root.join("grant.json"),
            &(ticket, hex::encode(key.as_bytes()), digest(&clear)),
        )?;
        let receipt = root.join("collected.json");
        tokio::select! {
            result = source.serve(dir.clone(), key) => {
                result?;
                anyhow::bail!("source closed before receipt");
            }
            proof = read_record::<TransferProof>(&receipt) => {
                assert_eq!(proof?.verify(&key)?, permit);
                Ok(())
            }
        }
    })
    .await
}

#[tokio::test]
#[ignore = "consumer role for scripts/test-peer-lan-netns.sh"]
async fn collect_result() -> Result<()> {
    let root = PathBuf::from(env::var("POOL_NETNS_FIXTURE")?);
    let dir = root.join("consumer");
    init(&dir)?;
    // The desktop already serves local inputs on its published port at pickup time.
    Peer::with_endpoint(Some(&dir), async |input_origin| {
        let mapped: SocketAddr = env::var("POOL_PEER_ADVERTISE")?.parse()?;
        assert_eq!(input_origin.address().direct, vec![mapped]);
        assert_eq!(input_origin.ep.bound_sockets().len(), 1);
        assert_eq!(input_origin.ep.bound_sockets()[0].port(), mapped.port());
        Peer::with_endpoint(None, async |receiver| {
            // Concurrent downloads must leave the published listener in place.
            let second = Peer::open(None).await?;
            let receiver_port = receiver.ep.bound_sockets()[0].port();
            let second_port = second.ep.bound_sockets()[0].port();
            assert_ne!(receiver_port, mapped.port());
            assert_ne!(second_port, mapped.port());
            assert_ne!(receiver_port, second_port);
            assert!(!receiver.address().direct.contains(&mapped));
            assert!(!second.address().direct.contains(&mapped));
            second.ep.close().await;
            publish(
                &root.join("receiver.json"),
                &(recipient(&dir)?, receiver.address().id),
            )?;
            let (ticket, key, expected): (Ticket, String, String) =
                read_record(&root.join("grant.json")).await?;
            let key = verifying(&key)?;
            let (permit, ciphertext, proof) =
                receiver.fetch_result(&ticket, &key, &dir, true).await?;
            assert_eq!(proof.verify(&key)?, permit);
            assert_eq!(digest(&ciphertext), permit.sha256);
            assert_eq!(digest(&decrypt(&dir, &ciphertext)?), expected);
            publish(&root.join("collected.json"), &proof)?;
            Ok(())
        })
        .await
    })
    .await
}
