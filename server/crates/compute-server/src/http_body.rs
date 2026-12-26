use anyhow::{Result, ensure};
use serde::de::DeserializeOwned;

pub(crate) async fn bounded_json<T: DeserializeOwned>(
    response: reqwest::Response,
    limit: usize,
) -> Result<T> {
    ensure!(response.status().is_success(), "upstream request failed");
    let mut response = response;
    ensure!(
        response.content_length().is_none_or(|n| n <= limit as u64),
        "remote JSON document too large"
    );
    let mut data = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(
            chunk.len() <= limit - data.len(),
            "remote JSON document too large"
        );
        data.extend_from_slice(&chunk);
    }
    Ok(serde_json::from_slice(&data)?)
}
