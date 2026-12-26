//! Serve a single pinned, publisher-approved CPU image to the local Docker
//! daemon during enrollment. An image load by tag can lose RepoDigests.
use super::*;
use axum::{
    Router,
    http::{HeaderMap, StatusCode, Uri},
    response::IntoResponse,
    routing::get,
};
use bytes::Bytes;
use compute_protocol::domain::{Kind, Template};

const BASE: &str = "127.0.0.1:5000/compute-pool/line-stats@sha256:";
const CONTENT: &str = "/usr/share/corekarma/cpu";
const MANIFEST: &str = "application/vnd.oci.image.manifest.v1+json";
const CONFIG_TYPE: &str = "application/vnd.oci.image.config.v1+json";
const LAYER: &str = "application/vnd.oci.image.layer.v1.tar";

fn read(name: &str, limit: usize) -> Result<Bytes> {
    let path = Path::new(CONTENT).join(name);
    runtime::trusted(&path)?;
    let file = fs::File::open(path)?;
    ensure!(file.metadata()?.is_file(), "expected regular image file");
    let mut data = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut data)?;
    ensure!(
        !data.is_empty() && data.len() <= limit,
        "invalid image file size"
    );
    Ok(data.into())
}

fn image_routes(reference: &str, manifest: Bytes, config: Bytes, layer: Bytes) -> Result<Router> {
    let id = digest(&manifest);
    ensure!(reference.strip_prefix(BASE) == Some(&id), "wrong CPU image");
    let metadata: serde_json::Value = serde_json::from_slice(&config)?;
    let arch = match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        _ => anyhow::bail!("unsupported CPU architecture"),
    };
    let config_id = format!("sha256:{}", digest(&config));
    let layer_id = format!("sha256:{}", digest(&layer));
    let expected = serde_json::json!({
        "schemaVersion":2,"mediaType":MANIFEST,
        "config":{"mediaType":CONFIG_TYPE,"size":config.len(),"digest":config_id},
        "layers":[{"mediaType":LAYER,"size":layer.len(),"digest":layer_id}]
    });
    ensure!(
        crate::strict_json::parse(&manifest)? == expected,
        "wrong CPU image content"
    );
    ensure!(
        metadata
            == serde_json::json!({
                "os":"linux","architecture":arch,
                "config":{"User":"65532:65532","Entrypoint":["/work/line-stats"]},
                "rootfs":{"type":"layers","diff_ids":[layer_id]}
            }),
        "incompatible CPU image configuration"
    );

    let objects = [
        (format!("manifests/sha256:{id}"), MANIFEST, manifest),
        (
            format!("blobs/{config_id}"),
            "application/octet-stream",
            config,
        ),
        (
            format!("blobs/{layer_id}"),
            "application/octet-stream",
            layer,
        ),
    ];
    let mut routes = Router::new().route("/v2/", get(|| async { "{}" }));
    for (path, kind, body) in objects {
        let mut headers = HeaderMap::new();
        headers.insert("content-type", kind.parse()?);
        headers.insert(
            "docker-content-digest",
            path.split_once('/').unwrap().1.parse()?,
        );
        let route = format!("/v2/compute-pool/line-stats/{path}");
        routes = routes.route(
            &route,
            get(move |uri: Uri| async move {
                if uri.query().is_some() {
                    return StatusCode::NOT_FOUND.into_response();
                }
                (headers, body).into_response()
            }),
        );
    }
    Ok(routes)
}

pub(super) async fn install(profile: &Profile, review: &crypto::Envelope) -> Result<()> {
    let template: Template = crypto::verify(
        &crypto::verifying(profile.publisher_public.trim())?,
        "catalog",
        review,
    )?;
    template.validate()?;
    ensure!(
        template.kind == Kind::LineStats
            && template.image.starts_with(BASE)
            && profile
                .policy
                .templates
                .contains(&format!("line-stats/{}", template.version))
            && profile.policy.images.contains(&template.image),
        "CPU package is outside local policy"
    );
    let engine = runtime::docker()?;
    if runtime::check_workload_image(&engine, &template.image)
        .await
        .is_ok()
    {
        return Ok(());
    }
    let app = image_routes(
        &template.image,
        read("manifest.json", LIMIT)?,
        read("config.json", LIMIT)?,
        read("layer.tar", 32 * 1024 * 1024)?,
    )?;
    // Bind first. Never ask the daemon to pull from someone else's listener.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:5000").await?;
    let mut pull = clean_command("/usr/bin/docker");
    pull.args([
        "--host",
        "unix:///var/run/docker.sock",
        "image",
        "pull",
        &template.image,
    ])
    .stdout(Stdio::null())
    .stderr(Stdio::null());
    tokio::select! {
        result = timeout(Duration::from_secs(45), pull.status()) => {
            ensure!(result??.success(), "local CPU image import failed");
        }
        _ = axum::serve(listener, app) => anyhow::bail!("local CPU image import interrupted"),
    }
    runtime::check_workload_image(&engine, &template.image).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;

    #[tokio::test]
    async fn digest_binding_and_read_only_routes() -> Result<()> {
        let layer = Bytes::from_static(b"controlled test");
        let id = format!("sha256:{}", digest(&layer));
        let config = Bytes::from(serde_json::to_vec(&serde_json::json!({
            "os":"linux","architecture":if cfg!(target_arch="aarch64") {"arm64"} else {"amd64"},
            "config":{"User":"65532:65532","Entrypoint":["/work/line-stats"]},
            "rootfs":{"type":"layers","diff_ids":[id]}
        }))?);
        let manifest = Bytes::from(serde_json::to_vec(&serde_json::json!({
            "schemaVersion":2,"mediaType":MANIFEST,
            "config":{"mediaType":CONFIG_TYPE,"size":config.len(),"digest":format!("sha256:{}",digest(&config))},
            "layers":[{"mediaType":LAYER,"size":layer.len(),"digest":id}]
        }))?);
        let reference = format!("{BASE}{}", digest(&manifest));
        assert!(image_routes(&reference, manifest.clone(), config.clone(), Bytes::new()).is_err());
        assert!(image_routes(BASE, manifest.clone(), config.clone(), layer.clone()).is_err());
        let app = image_routes(&reference, manifest, config, layer)?;
        let url = format!("/v2/compute-pool/line-stats/blobs/{id}");
        for (method, path, status) in [
            ("GET", url.as_str(), 200),
            ("HEAD", &url, 200),
            ("POST", &url, 405),
            ("GET", "/v2/_catalog", 404),
            ("GET", "/v2/compute-pool/line-stats/manifests/latest", 404),
        ] {
            let request = Request::builder()
                .method(method)
                .uri(path)
                .body(Body::empty())?;
            assert_eq!(app.clone().oneshot(request).await?.status(), status);
        }
        Ok(())
    }
}
