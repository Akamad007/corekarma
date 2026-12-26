//! Test-only catalog fixture. Use inside a disposable pool with a fresh publisher key.
use anyhow::{Result, ensure};
use compute_client::net::{load, private};
use compute_protocol::{
    crypto::{sign, signing},
    domain::*,
};
use std::{env, fs, path::Path};
fn main() -> Result<()> {
    let args: Vec<_> = env::args().collect();
    ensure!(
        args.len() == 4,
        "fixture TEMPLATE EPHEMERAL_KEY REVIEW_OUTPUT"
    );
    ensure!(
        env::var("COMPUTE_POOL_DISPOSABLE").as_deref() == Ok("yes"),
        "disposable test only"
    );
    let t: Template = load(Path::new(&args[1]))?;
    t.validate()?;
    // Only the private diagnostic with recorded hardware and scan evidence
    // (server/docs/security-audit-2026-12-19.md). Never accept a new GPU image here.
    let diagnostic = t.kind == Kind::VectorAdd
        && t.version == 1
        && t.image
            == "127.0.0.1:5001/pool/vector-qualified-image@sha256:0eb4af6df916864da7f7144a26c8a1c43c0450378297cac08338017b5d84b69f";
    ensure!(
        t.publisher == "disposable-fixture"
            && (diagnostic || matches!(t.kind, Kind::LineStats | Kind::WavFlac)),
        "fixture scope"
    );
    let envelope = sign(&signing(&fs::read_to_string(&args[2])?)?, "catalog", &t)?;
    private(Path::new(&args[3]), serde_json::to_vec_pretty(&envelope)?)
}
