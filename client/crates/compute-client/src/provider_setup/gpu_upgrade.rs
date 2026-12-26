//! Explicit machine-bound upgrade for a previously enrolled owner-only LAN
//! client. Neither a remote job nor a catalog update can invoke this path.
use super::*;
use compute_protocol::{
    domain::{Kind, Template},
    wire::{GPU_PROFILE, gpu_uuid},
};

const PLAN: &str = "/usr/share/corekarma/owner-gpu.json";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Upgrade {
    node: Uuid,
    uuid: String,
    policy_sha256: String,
    review: crypto::Envelope,
}

fn extend(mut policy: Policy, uuid: &str, template: &Template) -> Result<Policy> {
    template.validate()?;
    ensure!(
        gpu_uuid(uuid)
            && template.kind == Kind::VectorAdd
            && template.max.cpu_millis <= 1000
            && template.max.ram_mib <= 4096
            && template.max.scratch_mib <= 256
            && template.timeout_s <= policy.max_seconds
            && policy.limits.gpus == 0
            && policy.gpu_uuids.is_empty()
            && policy.concurrency == 1
            && policy.assets.len() == 1
            && policy.assets.contains("owner")
            && policy.organizations.len() == 1
            && policy.organizations.contains(&policy.owner),
        "GPU upgrade requires a single-slot owner-only CPU policy and bounded vector diagnostic"
    );
    policy.limits.gpus = 1;
    policy.limits.cpu_millis = policy.limits.cpu_millis.max(template.max.cpu_millis);
    policy.limits.ram_mib = policy.limits.ram_mib.max(template.max.ram_mib);
    policy.limits.scratch_mib = policy.limits.scratch_mib.max(template.max.scratch_mib);
    policy.gpu_uuids.insert(uuid.into());
    policy.images.insert(template.image.clone());
    policy
        .templates
        .insert(format!("{}/{}", template.kind.id(), template.version));
    policy.profiles.insert(GPU_PROFILE.into());
    policy.revision = policy
        .revision
        .checked_add(1)
        .context("policy revision overflow")?;
    Ok(policy)
}

pub async fn apply() -> Result<()> {
    // SAFETY: geteuid has no preconditions.
    ensure!(
        unsafe { libc::geteuid() } == 0,
        "local administrator required"
    );
    let config = Path::new(CONFIG);
    runtime::trusted(config)?;
    let _setup =
        local_journal::try_lock(&config.join(".setup.lock"))?.context("setup in progress")?;
    let upgrade: Upgrade = serde_json::from_slice(&read_bounded(Path::new(PLAN))?)?;
    let host = supervisor::load_host(&config.join("host.json"))?;
    ensure!(
        upgrade.node == host.node && host.policy == config.join("policy.json"),
        "GPU selection belongs to a different installation"
    );
    let publisher = crypto::verifying(fs::read_to_string(&host.publisher_public)?.trim())?;
    let template: Template = crypto::verify(&publisher, "catalog", &upgrade.review)?;
    let original = read_bounded(&host.policy)?;
    let profile: Profile = serde_json::from_slice(&read_bounded(Path::new(PROFILE))?)?;
    ensure!(
        digest(&serde_json::to_vec(&profile.policy)?) == upgrade.policy_sha256,
        "unexpected base profile"
    );
    let next = extend(profile.policy, &upgrade.uuid, &template)?;
    let bytes = serde_json::to_vec(&next)?;
    if original == bytes {
        return Ok(());
    }
    ensure!(
        digest(&original) == upgrade.policy_sha256,
        "local policy changed, refusing upgrade"
    );
    // Validate the candidate with exactly the checks run on every offer,
    // including Docker digest, boot-specific evidence, CDI, driver and UUID.
    let mut candidate = tempfile::NamedTempFile::new_in(config)?;
    candidate.write_all(&bytes)?;
    candidate
        .as_file()
        .set_permissions(fs::Permissions::from_mode(0o644))?;
    candidate.as_file().sync_all()?;
    let mut test = host.clone();
    test.policy = candidate.path().to_owned();
    let offer = test.doctor().await?;
    ensure!(
        offer.gpu_uuids == [upgrade.uuid] && offer.limits.gpus == 1,
        "selected NVIDIA card did not pass current-boot qualification, driver or availability checks"
    );
    let admission = supervisor::LocalAdmission::lock(&host.state)?;
    ensure!(
        host.sharing_state()?.selection?.is_none()
            && read_bounded(&host.policy)? == original
            && supervisor::pending_records(&host.state)?.is_empty(),
        "existing local selection, policy change or outstanding attempt prevents GPU activation"
    );
    install_once(&config.join("policy.before-owner-gpu.json"), &original)?;
    admission.pause_new()?;
    candidate.persist(&host.policy)?;
    fs::File::open(config)?.sync_all()?;
    println!("Qualified one owner-only GPU. Review and resume in the client.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upgrade_preserves_local_scope_and_rejects_paid_or_unbounded_changes() -> Result<()> {
        let policy: Policy =
            serde_json::from_str(include_str!("../../../../examples/overnight-provider.json"))?;
        let uuid = "GPU-01234567-89ab-cdef-0123-456789abcdef";
        let hash = digest(b"test");
        let mut template = Template {
            kind: Kind::VectorAdd,
            version: 1,
            image: format!("test/vector@sha256:{hash}"),
            publisher: "test".into(),
            sbom_sha256: hash.clone(),
            provenance_sha256: hash,
            license: "Apache-2.0".into(),
            max: compute_protocol::domain::Resources {
                cpu_millis: 1000,
                ram_mib: 4096,
                scratch_mib: 256,
                gpus: 1,
            },
            timeout_s: 90,
            output_bytes: 2048,
        };
        let next = extend(policy.clone(), uuid, &template)?;
        assert_eq!(next.gpu_uuids.len(), 1);
        assert!(next.gpu_uuids.contains(uuid));
        assert_eq!(next.pools, policy.pools);
        assert_eq!(next.owner, policy.owner);
        assert_eq!(next.windows, policy.windows);
        assert!(next.templates.is_superset(&policy.templates));
        assert!(extend(next, uuid, &template).is_err());
        assert!(extend(policy.clone(), "GPU-1", &template).is_err());
        let mut paid = policy.clone();
        paid.assets.insert("contribution".into());
        assert!(extend(paid, uuid, &template).is_err());
        template.max.ram_mib = 8192;
        assert!(extend(policy, uuid, &template).is_err());
        Ok(())
    }
}
