//! Receive-only handoff for a co-installed provider and consumer. The local
//! caller never chooses a network destination, filesystem path, or command.
use super::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::time::timeout;

const SOCKET: &str = "/run/corekarma-pickup/receiver.sock";
const MAX_FRAME: usize = 16384;

async fn write(stream: &mut UnixStream, value: &impl serde::Serialize) -> Result<()> {
    let bytes = serde_json::to_vec(value)?;
    ensure!(bytes.len() <= MAX_FRAME, "oversized pickup frame");
    stream.write_u32(bytes.len() as u32).await?;
    stream.write_all(&bytes).await?;
    Ok(())
}

async fn read<T: serde::de::DeserializeOwned>(stream: &mut UnixStream) -> Result<T> {
    let len = stream.read_u32().await? as usize;
    ensure!(len <= MAX_FRAME, "oversized pickup frame");
    let mut data = vec![0; len];
    stream.read_exact(&mut data).await?;
    Ok(serde_json::from_slice(&data)?)
}

pub(crate) struct Pickup {
    pub address: Address,
    stream: UnixStream,
}

pub(crate) async fn connect(key: &VerifyingKey) -> Option<Pickup> {
    if !cfg!(target_os = "linux") || !crate::private_lan::required().ok()? {
        return None;
    }
    timeout(Duration::from_secs(2), async {
        // systemd owns the directory lifecycle. Only the agent can write here.
        let parent = fs::symlink_metadata(Path::new(SOCKET).parent()?).ok()?;
        let mut stream = UnixStream::connect(SOCKET).await.ok()?;
        if !parent.is_dir()
            || parent.mode() & 0o022 != 0
            || stream.peer_cred().ok()?.uid() != parent.uid()
        {
            return None;
        }
        let (server, address): (String, Address) = read(&mut stream).await.ok()?;
        address.validate().ok()?;
        if server != hex::encode(key.as_bytes())
            || !(1..=4).contains(&address.direct.len())
            || address
                .direct
                .iter()
                .any(|a| !crate::private_lan::destination(a.ip()) || a.ip().is_loopback())
        {
            return None;
        }
        Some(Pickup { address, stream })
    })
    .await
    .ok()
    .flatten()
}

impl Pickup {
    pub async fn receive(
        mut self,
        ticket: &Ticket,
        permit: &Permit,
        key: &VerifyingKey,
    ) -> Result<(Permit, Vec<u8>, TransferProof)> {
        let deadline = permit_deadline(permit)?;
        tokio::time::timeout_at(deadline, async {
            write(&mut self.stream, &ticket.permit).await?;
            let proof: TransferProof = read(&mut self.stream)
                .await
                .context(DirectResultUnavailable)?;
            ensure!(
                proof.verify(key)? == *permit
                    && permit.receiver == self.address.id
                    && permit.content == Content::EncryptedResult,
                "unexpected shared receipt"
            );
            permit.authorize(&ticket.peer.id, &self.address.id, UtcInstant::now())?;
            let mut bytes = vec![0; permit.bytes as usize];
            self.stream.read_exact(&mut bytes).await?;
            ensure!(
                digest(&bytes) == permit.sha256,
                "local result digest mismatch"
            );
            check_transfer_time(permit, deadline)?;
            Ok((permit.clone(), bytes, proof))
        })
        .await?
    }
}

#[cfg(target_os = "linux")]
impl Peer {
    pub async fn serve_local_pickup(
        self,
        storage: PathBuf,
        key: VerifyingKey,
        uid: u32,
    ) -> Result<()> {
        ensure!(
            crate::private_lan::required()? && (1000..65534).contains(&uid),
            "invalid pickup settings"
        );
        let listener = tokio::net::UnixListener::bind(SOCKET)?;
        // The operator and provider use different accounts. Authenticate the
        // kernel-supplied uid before reading or sending any application bytes.
        fs::set_permissions(SOCKET, fs::Permissions::from_mode(0o666))?;
        let mut tasks = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                Some(_) = tasks.join_next(), if !tasks.is_empty() => (),
                incoming = listener.accept() => {
                    let (stream,_) = incoming?;
                    if !stream.peer_cred().is_ok_and(|cred| cred.uid() == uid)
                        || tasks.len() >= RENDEZVOUS_WORKERS { continue; }
                    let peer = self.clone();
                    let dir = storage.clone();
                    tasks.spawn(async move {
                        let result = timeout(Duration::from_secs(70),peer.handoff(stream, &dir, &key)).await;
                        if !matches!(result, Ok(Ok(()))) {
                            tracing::debug!("local result handoff unavailable");
                        }
                    });
                }
            }
        }
    }

    async fn handoff(&self, mut stream: UnixStream, dir: &Path, key: &VerifyingKey) -> Result<()> {
        // Subscribe before announcing the address. The source can arrive
        // while the consumer is still checking the dispatch signature.
        let mut offers = self.offers.subscribe();
        let address = Address {
            id: self.address().id,
            direct: self.result_candidates()?,
        };
        write(&mut stream, &(hex::encode(key.as_bytes()), &address)).await?;
        let envelope: Envelope = timeout(Duration::from_secs(10), read(&mut stream)).await??;
        let p: Permit = verify(key, "peer-read", &envelope)?;
        p.authorize(&p.source, &address.id, UtcInstant::now())?;
        ensure!(
            p.content == Content::EncryptedResult && p.bytes > 0 && p.source != p.receiver,
            "only remote encrypted results may use the shared listener"
        );
        let source: EndpointId = p.source.parse()?;
        let connection = timeout(RENDEZVOUS_CONNECT, async {
            loop {
                let (id, conn) = offers.recv().await?;
                if id == p.transfer && conn.remote_id() == source {
                    break anyhow::Ok(conn);
                }
            }
        })
        .await??;
        drop(offers);
        let ticket = Ticket {
            peer: Address {
                id: p.source.clone(),
                direct: vec![],
            },
            permit: envelope,
        };
        let (_, data, proof) = self
            .fetch_inner(&ticket, key, Some(dir), true, Some(connection))
            .await?;
        write(&mut stream, &proof).await?;
        stream.write_all(&data).await?;
        Self::clear_result_checkpoint(dir, &p)?;
        tracing::info!(attempt=%p.attempt,transfer=%p.transfer,bytes=data.len(),"delivered encrypted result to local operator");
        Ok(())
    }
}

#[cfg(all(target_os = "linux", test))]
mod tests {
    use super::*;
    use compute_protocol::crypto::sign;

    #[tokio::test]
    async fn rejects_oversized_local_frames() -> Result<()> {
        let (mut a, mut b) = UnixStream::pair()?;
        a.write_u32(u32::MAX).await?;
        assert!(read::<Envelope>(&mut b).await.is_err());
        Ok(())
    }

    #[tokio::test]
    #[ignore = "requires UDP loopback: POOL_PEER_BIND=127.0.0.1:0 POOL_ALLOWED_PRIVATE_PEERS=127.0.0.1"]
    async fn shared_listener_requires_signed_result_and_routes_only_matching_transfer() -> Result<()>
    {
        let tmp = tempfile::tempdir()?;
        let origin = tmp.path().join("origin");
        let storage = tmp.path().join("storage");
        init(&origin)?;
        init(&storage)?;
        let producer = Peer::open(Some(&origin)).await?;
        let receiver = Peer::open(Some(&storage)).await?;
        let key = generate_signing_key()?;
        let verifying = key.verifying_key();
        let recipient = recipient(&storage)?;
        let ciphertext = encrypt(&recipient, &vec![7; result_chunks::CHUNK + 17])?;
        let tenant = Uuid::new_v4();
        let permit = Permit {
            transfer: Uuid::new_v4(),
            tenant,
            attempt: Uuid::new_v4(),
            fence: 1,
            content: Content::EncryptedResult,
            result_recipient: recipient,
            sha256: save(&origin, tenant, Content::EncryptedResult, &ciphertext)?,
            bytes: ciphertext.len().try_into()?,
            source: producer.address().id,
            receiver: receiver.address().id,
            expires: UtcInstant::now() + time::Duration::seconds(30),
        };
        let serving = tokio::spawn({
            let peer = receiver.clone();
            let dir = storage.clone();
            async move { peer.serve(dir, verifying).await }
        });
        let mut wrong_kind = permit.clone();
        wrong_kind.content = Content::Input;
        let mut wrong_receiver = permit.clone();
        wrong_receiver.receiver = producer.address().id;
        for invalid in [
            sign(&generate_signing_key()?, "peer-read", &permit)?,
            sign(&key, "peer-read", &wrong_kind)?,
            sign(&key, "peer-read", &wrong_receiver)?,
        ] {
            let (mut a, b) = UnixStream::pair()?;
            write(&mut a, &invalid).await?;
            assert!(
                timeout(
                    Duration::from_secs(1),
                    receiver.handoff(b, &storage, &verifying)
                )
                .await?
                .is_err()
            );
        }
        let (mut stream, b) = UnixStream::pair()?;
        let broker = tokio::spawn({
            let peer = receiver.clone();
            async move { peer.handoff(b, &storage, &verifying).await }
        });
        let (_, address): (String, Address) = read(&mut stream).await?;
        let ticket = Ticket {
            peer: producer.address(),
            permit: sign(&key, "peer-read", &permit)?,
        };
        let source = tokio::spawn({
            let peer = producer.clone();
            let remote = receiver.address();
            let p = permit.clone();
            async move {
                peer.connect_to_receiver(&origin, &verifying, p, remote)
                    .await
            }
        });
        let (_, data, proof) = timeout(
            Duration::from_secs(8),
            Pickup { address, stream }.receive(&ticket, &permit, &verifying),
        )
        .await??;
        assert_eq!(data, ciphertext);
        assert_eq!(proof.verify(&verifying)?, permit);
        broker.await??;
        source.await??;
        serving.abort();
        producer.ep.close().await;
        receiver.ep.close().await;
        Ok(())
    }
}
