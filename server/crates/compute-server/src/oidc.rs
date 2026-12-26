//! Exchange a verified, audience-restricted OIDC access JWT for a scoped API token.
use crate::http_body::bounded_json;
use crate::{
    App,
    api::{R, ensure_api},
    consumer_tokens, operator_access,
};
use anyhow::{Context, Result, ensure};
use axum::{Json, extract::State, http::HeaderMap};
use compute_protocol::clock::UtcInstant;
use jsonwebtoken::{
    Algorithm, DecodingKey, Validation, decode, decode_header,
    jwk::{AlgorithmParameters, Jwk, JwkSet, KeyAlgorithm, KeyOperations, PublicKeyUse},
};
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;
use uuid::Uuid;

const MAX_DISCOVERY_BYTES: usize = 64 * 1024;
const MAX_JWKS_BYTES: usize = 256 * 1024;

fn signing_key<'a>(keys: &'a JwkSet, kid: &str) -> Result<&'a Jwk> {
    ensure!(!kid.is_empty(), "empty signing key ID");
    let mut matches = keys
        .keys
        .iter()
        .filter(|k| k.common.key_id.as_deref() == Some(kid));
    let key = matches.next().context("unknown signing key")?;
    ensure!(matches.next().is_none(), "ambiguous signing key ID");
    let policy = &key.common;
    ensure!(
        matches!(key.algorithm, AlgorithmParameters::RSA(_))
            && policy
                .key_algorithm
                .is_none_or(|alg| alg == KeyAlgorithm::RS256)
            && policy
                .public_key_use
                .as_ref()
                .is_none_or(|u| *u == PublicKeyUse::Signature)
            && policy
                .key_operations
                .as_ref()
                .is_none_or(|ops| ops.contains(&KeyOperations::Verify)),
        "key is not authorized for RS256 verification"
    );
    Ok(key)
}

#[derive(Default)]
struct KeyCache {
    current: Option<(Instant, JwkSet)>,
    retry_after: Option<Instant>,
}
#[derive(Deserialize)]
struct Metadata {
    issuer: String,
    jwks_uri: String,
}
#[derive(Deserialize)]
struct Claims {
    sub: String,
    exp: i64,
    scope: String,
}
pub(crate) struct Oidc {
    issuer: String,
    audience: String,
    client: reqwest::Client,
    keys: Mutex<KeyCache>,
}
impl Oidc {
    pub fn configured() -> Result<Option<Arc<Self>>> {
        let Ok(issuer) = std::env::var("POOL_OIDC_ISSUER") else {
            return Ok(None);
        };
        let url = reqwest::Url::parse(&issuer)?;
        ensure!(
            url.scheme() == "https"
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none(),
            "HTTPS issuer required"
        );
        let audience = std::env::var("POOL_OIDC_AUDIENCE")?;
        ensure!(!audience.is_empty(), "OIDC audience required");
        Ok(Some(Arc::new(Self {
            issuer,
            audience,
            client: reqwest::Client::builder()
                .https_only(true)
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(5))
                .build()?,
            keys: Mutex::new(KeyCache::default()),
        })))
    }
    async fn claims(&self, jwt: &str) -> Result<Claims> {
        ensure!(jwt.len() <= 16384, "token length");
        let header = decode_header(jwt)?;
        ensure!(header.alg == Algorithm::RS256, "unsupported algorithm");
        let kid = header.kid.context("key ID required")?;
        let mut cached = self.keys.lock().await;
        if cached
            .current
            .as_ref()
            .is_none_or(|(ts, _)| ts.elapsed() >= Duration::from_secs(300))
        {
            ensure!(
                cached.retry_after.is_none_or(|t| Instant::now() >= t),
                "issuer temporarily unavailable"
            );
            cached.retry_after = Some(Instant::now() + Duration::from_secs(15));
            let metadata = self
                .client
                .get(format!(
                    "{}/.well-known/openid-configuration",
                    self.issuer.trim_end_matches('/')
                ))
                .send()
                .await?;
            let meta: Metadata = bounded_json(metadata, MAX_DISCOVERY_BYTES).await?;
            let uri = reqwest::Url::parse(&meta.jwks_uri)?;
            ensure!(
                meta.issuer == self.issuer
                    && uri.origin() == reqwest::Url::parse(&self.issuer)?.origin(),
                "unexpected OIDC metadata"
            );
            let response = self.client.get(uri).send().await?;
            let keys = bounded_json(response, MAX_JWKS_BYTES).await?;
            cached.current = Some((Instant::now(), keys));
            cached.retry_after = None;
        }
        let keys = &cached
            .current
            .as_ref()
            .context("issuer keys unavailable")?
            .1;
        let key = DecodingKey::from_jwk(signing_key(keys, &kid)?)?;
        drop(cached);
        let mut validation = Validation::new(Algorithm::RS256);
        validation.set_issuer(&[&self.issuer]);
        validation.set_audience(&[&self.audience]);
        validation.set_required_spec_claims(&["iss", "aud", "sub", "exp"]);
        validation.validate_nbf = true;
        validation.leeway = 0;
        let c = decode::<Claims>(jwt, &key, &validation)?.claims;
        ensure!(
            c.sub.len() <= 255 && c.scope.split_whitespace().any(|s| s == "compute.consumer"),
            "consumer scope required"
        );
        Ok(c)
    }
}
pub(crate) async fn exchange(State(a): State<App>, h: HeaderMap) -> R<Json<Value>> {
    let config = a.oidc.as_ref().context("OIDC disabled")?;
    let jwt = crate::api::single_header(&h, "authorization")
        .and_then(|s| s.strip_prefix("Bearer "))
        .context("identity required")?;
    let c = config.claims(jwt).await?;
    let now = UtcInstant::now();
    let expiry = UtcInstant::from_timestamp(c.exp.min(now.timestamp() + 3600), 0)
        .context("invalid identity expiry")?;
    ensure_api(expiry > now, "identity expired")?;
    let token = issue_consumer(&a.pg, &config.issuer, &c.sub, expiry).await?;
    Ok(Json(json!({"token":token,"expires":expiry.timestamp()})))
}

async fn issue_consumer(pg: &PgPool, issuer: &str, subject: &str, expiry: UtcInstant) -> R<String> {
    let mut tx = pg.begin().await?;
    let owner: Uuid = sqlx::query_scalar(
        "SELECT o.account FROM oidc_identities o JOIN accounts a ON a.id=o.account
         WHERE o.issuer=$1 AND o.subject=$2 AND NOT a.disabled FOR SHARE OF a,o",
    )
    .bind(issuer)
    .bind(subject)
    .fetch_one(&mut *tx)
    .await?;
    let token = consumer_tokens::issue(
        tx,
        owner,
        consumer_tokens::Origin::Oidc {
            issuer,
            subject,
            expires: expiry,
        },
        consumer_tokens::Access::Work,
    )
    .await?;
    Ok(token.secret)
}

pub(crate) async fn map(pg: &PgPool, account: Uuid, issuer: &str, subject: &str) -> Result<()> {
    let mut tx = pg.begin().await?;
    sqlx::query("INSERT INTO oidc_identities(issuer,subject,account) VALUES($1,$2,$3)")
        .bind(issuer)
        .bind(subject)
        .bind(account)
        .execute(&mut *tx)
        .await?;
    operator_access::record(
        &mut tx,
        "oidc_identities",
        "oidc.mapped",
        account,
        json!({}),
    )
    .await?;
    tx.commit().await?;
    Ok(())
}

pub(crate) async fn unmap(pg: &PgPool, account: Uuid, issuer: &str, subject: &str) -> Result<bool> {
    let mut tx = pg.begin().await?;
    let removed =
        sqlx::query("DELETE FROM oidc_identities WHERE issuer=$1 AND subject=$2 AND account=$3")
            .bind(issuer)
            .bind(subject)
            .bind(account)
            .execute(&mut *tx)
            .await?
            .rows_affected()
            == 1;
    if removed {
        operator_access::record(
            &mut tx,
            "oidc_identities",
            "oidc.unmapped",
            account,
            json!({}),
        )
        .await?;
    }
    tx.commit().await?;
    Ok(removed)
}
#[cfg(test)]
mod tests {
    use super::*;
    use axum::{
        Router,
        body::{Body, Bytes},
        http::{StatusCode, header},
        response::IntoResponse,
        routing::get,
    };
    use sqlx::Executor;
    use std::convert::Infallible;

    #[tokio::test]
    #[ignore = "uses a disposable PostgreSQL schema in DATABASE_URL"]
    async fn concurrent_token_issuers_share_one_account_quota() -> Result<()> {
        let (primary, schema, app, _) = crate::qualification::test_database().await?;
        let account = Uuid::new_v4();
        sqlx::query("INSERT INTO accounts(id,name) VALUES($1,$2)")
            .bind(account)
            .bind(account.to_string())
            .execute(&app.pg)
            .await?;
        let issuer = "https://issuer.example";
        let subject = "quota-member";
        map(&app.pg, account, issuer, subject).await?;
        let expires = UtcInstant::now() + time::Duration::minutes(5);
        let oidc = || issue_consumer(&app.pg, issuer, subject, expires);
        for _ in 0..7 {
            oidc()
                .await
                .map_err(|_| anyhow::anyhow!("token denied below quota"))?;
        }
        let password = async {
            let mut tx = app.pg.begin().await?;
            sqlx::query("SELECT id FROM accounts WHERE id=$1 FOR SHARE")
                .bind(account)
                .fetch_one(&mut *tx)
                .await?;
            consumer_tokens::issue(
                tx,
                account,
                consumer_tokens::Origin::PasswordSession { expires },
                consumer_tokens::Access::ReadOnly,
            )
            .await
            .map(|token| token.secret)
        };
        let (oidc, password) = tokio::join!(oidc(), password);
        let mut accepted = 0;
        for response in [oidc, password] {
            match response {
                Ok(_) => accepted += 1,
                Err(error) => assert_eq!(
                    error.into_response().status(),
                    StatusCode::TOO_MANY_REQUESTS
                ),
            }
        }
        assert_eq!(accepted, 1);
        let stored: i64 = sqlx::query_scalar("SELECT count(*) FROM tokens WHERE account=$1")
            .bind(account)
            .fetch_one(&app.pg)
            .await?;
        assert_eq!(stored, 8);
        app.pg.close().await;
        primary
            .execute(format!("DROP SCHEMA {schema} CASCADE").as_str())
            .await?;
        Ok(())
    }

    #[tokio::test]
    #[ignore = "uses a disposable PostgreSQL schema in DATABASE_URL"]
    async fn unmapping_revokes_only_linked_tokens_and_sessions() -> Result<()> {
        use crate::{api, console};

        let (primary, schema, app, _) = crate::qualification::test_database().await?;
        let account = Uuid::new_v4();
        let replacement = Uuid::new_v4();
        for id in [account, replacement] {
            sqlx::query("INSERT INTO accounts(id,name) VALUES($1,$2)")
                .bind(id)
                .bind(id.to_string())
                .execute(&app.pg)
                .await?;
        }
        let issuer = "https://issuer.example";
        map(&app.pg, account, issuer, "old-member").await?;
        map(&app.pg, account, issuer, "other-member").await?;
        let expiry = UtcInstant::now() + time::Duration::minutes(5);
        let issue = |subject| issue_consumer(&app.pg, issuer, subject, expiry);
        let (first, second, other) = tokio::join!(
            issue("old-member"),
            issue("old-member"),
            issue("other-member")
        );
        let first = first.map_err(|_| anyhow::anyhow!("first exchange failed"))?;
        let second = second.map_err(|_| anyhow::anyhow!("second exchange failed"))?;
        let other = other.map_err(|_| anyhow::anyhow!("independent exchange failed"))?;
        let manual = "a".repeat(64);
        sqlx::query("INSERT INTO tokens(digest,account,scope,expires) VALUES($1,$2,'consumer',$3)")
            .bind(compute_protocol::domain::digest(manual.as_bytes()))
            .bind(account)
            .bind(expiry)
            .execute(&app.pg)
            .await?;
        let headers = |token: &str| -> Result<HeaderMap> {
            let mut h = HeaderMap::new();
            h.insert(header::AUTHORIZATION, format!("Bearer {token}").parse()?);
            Ok(h)
        };
        for token in [&first, &second, &other, &manual] {
            assert_eq!(
                api::user(&app, &headers(token)?, "consumer").await.ok(),
                Some(account)
            );
        }
        let first_digest = compute_protocol::domain::digest(first.as_bytes());
        let browser = console::create_session(
            app.pg.begin().await?,
            &HeaderMap::new(),
            (account, "consumer".into(), expiry),
            Some(&first_digest),
            false,
        )
        .await
        .map_err(|_| anyhow::anyhow!("browser session creation failed"))?;
        let cookie = browser
            .headers()
            .get(header::SET_COOKIE)
            .context("missing session cookie")?;
        let mut browser_headers = HeaderMap::new();
        browser_headers.insert(
            header::COOKIE,
            cookie
                .to_str()?
                .split(';')
                .next()
                .context("invalid session cookie")?
                .parse()?,
        );
        let digest = console::cookie_digest(&browser_headers).context("browser session missing")?;
        let browser_account = || async {
            let mut tx = app.pg.begin().await?;
            let session = console::active_session(&mut tx, &digest)
                .await
                .map_err(|_| anyhow::anyhow!("browser session lookup failed"))?;
            tx.commit().await?;
            Ok::<_, anyhow::Error>(session.map(|(account, _, _)| account))
        };
        assert_eq!(browser_account().await?, Some(account));

        assert!(!unmap(&app.pg, replacement, issuer, "old-member").await?);
        let (mut active, _) = api::user_tx(&app, &headers(&first)?, "consumer")
            .await
            .map_err(|_| anyhow::anyhow!("active authorization denied"))?;
        let blocker: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
            .fetch_one(&mut *active.db)
            .await?;
        let pg = app.pg.clone();
        let removal = tokio::spawn(async move { unmap(&pg, account, issuer, "old-member").await });
        crate::qualification::wait_for_lock(&app, blocker).await?;
        active.commit().await?;
        assert!(removal.await??);
        assert!(!unmap(&app.pg, account, issuer, "old-member").await?);
        assert_eq!(browser_account().await?, None);
        assert!(issue("old-member").await.is_err());
        assert!(
            issue_consumer(&app.pg, issuer, "other-member", UtcInstant::now())
                .await
                .is_err()
        );

        map(&app.pg, replacement, issuer, "old-member").await?;
        let fresh = issue("old-member")
            .await
            .map_err(|_| anyhow::anyhow!("remapped exchange failed"))?;
        assert_eq!(
            api::user(&app, &headers(&fresh)?, "consumer").await.ok(),
            Some(replacement)
        );
        for token in [&first, &second] {
            assert!(api::user(&app, &headers(token)?, "consumer").await.is_err());
        }
        for token in [&other, &manual] {
            assert_eq!(
                api::user(&app, &headers(token)?, "consumer").await.ok(),
                Some(account)
            );
        }
        let events: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM outbox WHERE entity=$1 AND kind='oidc.unmapped'",
        )
        .bind(account)
        .fetch_one(&app.pg)
        .await?;
        assert_eq!(events, 1);
        app.pg.close().await;
        primary
            .execute(format!("DROP SCHEMA {schema} CASCADE").as_str())
            .await?;
        Ok(())
    }

    fn published(extra: Value) -> Value {
        let mut key = json!({"kty":"RSA","n":"AQAB","e":"AQAB","kid":"first"});
        key.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        key
    }

    #[test]
    fn verifier_respects_published_key_purpose_and_identity() {
        for (keys, allowed) in [
            (vec![published(json!({}))], true),
            (
                vec![published(
                    json!({"use":"sig","alg":"RS256","key_ops":["verify"]}),
                )],
                true,
            ),
            (vec![published(json!({"use":"enc"}))], false),
            (vec![published(json!({"alg":"RS512"}))], false),
            (vec![published(json!({"key_ops":["encrypt"]}))], false),
            (vec![published(json!({"key_ops":[]}))], false),
            (vec![published(json!({"kid":"second"}))], false),
            (vec![published(json!({})), published(json!({}))], false),
            (vec![json!({"kty":"oct","k":"AQAB","kid":"first"})], false),
        ] {
            let set: JwkSet = serde_json::from_value(json!({"keys":keys})).unwrap();
            assert_eq!(signing_key(&set, "first").is_ok(), allowed);
        }
    }

    #[tokio::test]
    async fn issuer_grant_requires_current_verification_authority() -> Result<()> {
        use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
        use jsonwebtoken::{EncodingKey, Header, encode};
        use std::process::Command;

        let dir = tempfile::tempdir()?;
        let pem = dir.path().join("issuer.pem");
        let generated = Command::new("openssl")
            .args(["genrsa", "-out"])
            .arg(&pem)
            .arg("2048")
            .output()?;
        ensure!(generated.status.success(), "test issuer key generation");
        let modulus = Command::new("openssl")
            .args(["rsa", "-noout", "-modulus", "-in"])
            .arg(&pem)
            .output()?;
        ensure!(modulus.status.success(), "test issuer public key");
        let modulus = std::str::from_utf8(&modulus.stdout)?
            .trim()
            .strip_prefix("Modulus=")
            .context("test issuer modulus")?;
        let mut key = published(
            json!({"n":URL_SAFE_NO_PAD.encode(hex::decode(modulus)?),"use":"sig","alg":"RS256"}),
        );
        let issuer = Oidc {
            issuer: "https://issuer.invalid".into(),
            audience: "compute-pool-test".into(),
            client: reqwest::Client::builder()
                .https_only(true)
                .no_proxy()
                .build()?,
            keys: Mutex::new(KeyCache::default()),
        };
        let mut header = Header::new(Algorithm::RS256);
        header.kid = Some("first".into());
        let now = UtcInstant::now().timestamp();
        let claims = json!({"iss":issuer.issuer,"aud":issuer.audience,"sub":"local-user",
            "scope":"compute.consumer","nbf":now-10,"exp":now+600});
        let signer = EncodingKey::from_rsa_pem(&std::fs::read(pem)?)?;
        let jwt = encode(&header, &claims, &signer)?;
        issuer.keys.lock().await.current = Some((
            Instant::now(),
            serde_json::from_value(json!({"keys":[key]}))?,
        ));
        assert_eq!(issuer.claims(&jwt).await?.sub, "local-user");
        for change in [
            json!({"nbf":now+30}),
            json!({"exp":now-10}),
            json!({"aud":"another-service"}),
        ] {
            let mut other = claims.clone();
            other
                .as_object_mut()
                .unwrap()
                .extend(change.as_object().unwrap().clone());
            assert!(
                issuer
                    .claims(&encode(&header, &other, &signer)?)
                    .await
                    .is_err()
            );
        }
        key["use"] = json!("enc");
        issuer.keys.lock().await.current = Some((
            Instant::now(),
            serde_json::from_value(json!({"keys":[key]}))?,
        ));
        assert!(issuer.claims(&jwt).await.is_err());
        Ok(())
    }

    #[tokio::test]
    async fn issuer_document_limit_applies_to_streams_without_content_length() -> Result<()> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let addr = listener.local_addr()?;
        let app = Router::new().route(
            "/",
            get(|| async {
                Body::from_stream(futures_util::stream::iter([
                    Ok::<_, Infallible>(Bytes::from_static(b"[1,")),
                    Ok(Bytes::from_static(b"2]")),
                ]))
            }),
        );
        let server = tokio::spawn(async move { axum::serve(listener, app).await });
        let http = reqwest::Client::builder().no_proxy().build()?;
        for limit in [5, 4] {
            let response = http.get(format!("http://{addr}/")).send().await?;
            assert!(response.content_length().is_none());
            let parsed = bounded_json::<Vec<u8>>(response, limit).await;
            if limit == 5 {
                assert_eq!(parsed?, [1, 2]);
            } else {
                assert!(parsed.is_err());
            }
        }
        server.abort();
        Ok(())
    }
}
