//! Local administrator opt-in shipped only in an explicit, node-bound upgrade.
use super::*;
use compute_protocol::{domain::PaidCpuMeter, wire::gpu_uuid};

const PLAN: &str = "/usr/share/corekarma/credit-opt-in.json";
const BACKUP: &str = "policy.before-credit-opt-in.json";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    node: Uuid,
    policy_sha256: String,
    consumer: Uuid,
    gpu: String,
}

fn updated_policy(plan: &Plan, original: &[u8]) -> Result<Vec<u8>> {
    ensure!(
        digest(original) == plan.policy_sha256,
        "local policy changed"
    );
    let mut policy: Policy = serde_json::from_slice(original)?;
    ensure!(
        !plan.consumer.is_nil()
            && plan.consumer != policy.owner
            && policy.assets.len() == 1
            && policy.assets.contains("owner"),
        "credit opt-in expects an owner-only policy and a distinct approved consumer"
    );
    ensure!(
        gpu_uuid(&plan.gpu)
            && policy.gpu_uuids.len() == 1
            && policy.gpu_uuids.contains(&plan.gpu)
            && policy.limits.gpus == 1
            && policy.templates.contains("vector-add/1"),
        "credit opt-in requires the existing approved vector GPU"
    );
    policy.assets = ["contribution".into()].into();
    policy.paid_cpu_meter = PaidCpuMeter::JobMinimum;
    policy.paid_gpu_results = true;
    ensure!(
        policy.accepts_result_gpu(),
        "the current rate floors do not permit fixed GPU results"
    );
    policy.organizations.insert(plan.consumer);
    policy.revision = policy
        .revision
        .checked_add(1)
        .context("policy revision overflow")?;
    Ok(serde_json::to_vec(&policy)?)
}

pub fn apply() -> Result<()> {
    // SAFETY: geteuid has no preconditions.
    ensure!(
        unsafe { libc::geteuid() } == 0,
        "local administrator required"
    );
    let config = Path::new(CONFIG);
    runtime::trusted(config)?;
    let _setup =
        local_journal::try_lock(&config.join(".setup.lock"))?.context("setup in progress")?;
    let plan: Plan = serde_json::from_slice(&read_bounded(Path::new(PLAN))?)?;
    let host = supervisor::load_host(&config.join("host.json"))?;
    ensure!(
        host.node == plan.node && host.policy == config.join("policy.json"),
        "credit opt-in belongs to a different installation"
    );
    let original = read_bounded(&host.policy)?;
    let backup_path = config.join(BACKUP);
    if digest(&original) != plan.policy_sha256 {
        let backup = read_bounded(&backup_path).context("local policy changed")?;
        ensure!(
            original == updated_policy(&plan, &backup)?,
            "local policy changed"
        );
        return Ok(());
    }
    let next = updated_policy(&plan, &original)?;
    let mut candidate = tempfile::NamedTempFile::new_in(config)?;
    candidate.write_all(&next)?;
    candidate
        .as_file()
        .set_permissions(fs::metadata(&host.policy)?.permissions())?;
    candidate.as_file().sync_all()?;

    let admission = supervisor::LocalAdmission::lock(&host.state)?;
    ensure!(
        supervisor::pending_records(&host.state)?.is_empty()
            && read_bounded(&host.policy)? == original,
        "local policy changed or an attempt is still outstanding"
    );
    install_once(&backup_path, &original)?;
    admission.pause_new()?;
    candidate.persist(&host.policy)?;
    fs::File::open(config)?.sync_all()?;
    println!("Credit sharing configured. Review your local selection and resume in CoreKarma.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opt_in_preserves_resources_and_rejects_stale_or_different_device() -> Result<()> {
        let mut policy: Policy =
            serde_json::from_str(include_str!("../../../../examples/overnight-provider.json"))?;
        let gpu = "GPU-01234567-89ab-cdef-0123-456789abcdef";
        policy.gpu_uuids.insert(gpu.into());
        policy.limits.gpus = 1;
        policy.templates.insert("vector-add/1".into());
        let original = serde_json::to_vec(&policy)?;
        let mut plan = Plan {
            node: Uuid::new_v4(),
            policy_sha256: digest(&original),
            consumer: Uuid::new_v4(),
            gpu: gpu.into(),
        };
        let after: Policy = serde_json::from_slice(&updated_policy(&plan, &original)?)?;
        policy.assets = ["contribution".into()].into();
        policy.paid_cpu_meter = PaidCpuMeter::JobMinimum;
        policy.paid_gpu_results = true;
        policy.organizations.insert(plan.consumer);
        policy.revision += 1;
        assert_eq!(serde_json::to_value(after)?, serde_json::to_value(policy)?);
        assert!(updated_policy(&plan, b"changed").is_err());
        plan.gpu = "GPU-ffffffff-ffff-ffff-ffff-ffffffffffff".into();
        assert!(updated_policy(&plan, &original).is_err());
        Ok(())
    }
}
