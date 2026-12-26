use crate::{
    App,
    api::{Denial, R, ensure_api, web_consumer},
    db,
};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, Query, State},
    http::{HeaderMap, StatusCode},
    routing::get,
};
use compute_protocol::clock::UtcInstant;
use compute_protocol::domain::{digest, hash_ok};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::types::Json as SqlJson;
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

const PAGE_SIZE: usize = 25;
const ACCOUNT_LIMIT: i64 = 2_000;

pub(crate) fn valid_label(label: &str) -> bool {
    !label.trim().is_empty() && label.chars().count() <= 64 && !label.chars().any(char::is_control)
}

pub(crate) fn routes() -> Router<App> {
    Router::new().route("/v1/batches", get(list)).route(
        "/v1/batches/{id}",
        get(detail)
            .put(register)
            .layer(DefaultBodyLimit::max(192 * 1024)),
    )
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    name: Option<String>,
    requests: Vec<BatchRequest>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct BatchRequest {
    request_id: Uuid,
    request_hash: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    label: Option<String>,
}

impl Manifest {
    fn validate(&self, id: Uuid) -> R<()> {
        ensure_api(
            self.requests
                .iter()
                .all(|request| request.label.as_deref().is_none_or(valid_label)),
            "use request labels of 1 to 64 characters without control characters",
        )?;
        ensure_api(
            self.name.as_ref().is_none_or(|name| {
                !name.trim().is_empty()
                    && name.chars().count() <= 80
                    && !name.chars().any(char::is_control)
            }),
            "use a batch name of up to 80 characters",
        )?;
        let mut ids = HashSet::new();
        ensure_api(
            !id.is_nil()
                && (1..=200).contains(&self.requests.len())
                && self.requests.iter().all(|row| {
                    !row.request_id.is_nil()
                        && ids.insert(row.request_id)
                        && row.request_hash.as_deref().is_none_or(hash_ok)
                }),
            "provide 1 to 200 unique request IDs with valid request hashes",
        )
    }
}

async fn register(
    State(app): State<App>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    Json(manifest): Json<Manifest>,
) -> R<Json<Value>> {
    let (mut tx, tenant) = web_consumer(&app, &headers, true).await?;
    manifest.validate(id)?;
    let hash = digest(&serde_jcs::to_vec(&manifest)?);
    db::admission_limits(&mut tx.db, tenant).await?;
    let prior: Option<String> = sqlx::query_scalar(
        "SELECT manifest_sha256 FROM consumer_batches WHERE tenant=$1 AND id=$2",
    )
    .bind(tenant)
    .bind(id)
    .fetch_optional(&mut *tx.db)
    .await?;
    if let Some(prior) = prior {
        if prior != hash {
            return Err(Denial(
                StatusCode::CONFLICT,
                "batch ID has different request metadata",
            )
            .into());
        }
    } else {
        let count: i64 =
            sqlx::query_scalar("SELECT count(*) FROM consumer_batches WHERE tenant=$1")
                .bind(tenant)
                .fetch_one(&mut *tx.db)
                .await?;
        if count >= ACCOUNT_LIMIT {
            return Err(Denial(
                StatusCode::INSUFFICIENT_STORAGE,
                "account batch history limit reached",
            )
            .into());
        }
        sqlx::query(
            "INSERT INTO consumer_batches(tenant,id,name,manifest_sha256) VALUES($1,$2,$3,$4)",
        )
        .bind(tenant)
        .bind(id)
        .bind(&manifest.name)
        .bind(hash)
        .execute(&mut *tx.db)
        .await?;
        sqlx::query(
            "INSERT INTO consumer_batch_requests(tenant,batch_id,position,request_id,request_hash,label)
             SELECT $1,$2,ordinality,(value->>'request_id')::uuid,value->>'request_hash',value->>'label'
             FROM jsonb_array_elements($3) WITH ORDINALITY AS item(value,ordinality)",
        )
        .bind(tenant)
        .bind(id)
        .bind(SqlJson(manifest.requests))
        .execute(&mut *tx.db)
        .await?;
    }
    tx.commit().await?;
    Ok(Json(json!({"id":id})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Filter {
    q: Option<String>,
    before: Option<Uuid>,
}

#[derive(Serialize, sqlx::FromRow)]
struct Summary {
    id: Uuid,
    name: Option<String>,
    created_at: UtcInstant,
    total: i64,
    accepted: i64,
    rejected: i64,
    unconfirmed: i64,
    needs_changes: i64,
    conflicts: i64,
    withdrawn: i64,
    #[serde(skip)]
    job_ids: Vec<Uuid>,
}

#[derive(sqlx::FromRow)]
struct JobFlags {
    id: Uuid,
    in_progress: bool,
    needs_attention: bool,
    ready_to_collect: bool,
}

#[derive(Default, Serialize)]
struct ExecutionSummary {
    jobs: usize,
    in_progress: usize,
    needs_attention: usize,
    ready_to_collect: usize,
    unavailable: usize,
}

#[derive(Serialize)]
struct HistoryRow {
    #[serde(flatten)]
    receipt: Summary,
    execution: ExecutionSummary,
}

async fn list(
    State(app): State<App>,
    headers: HeaderMap,
    Query(filter): Query<Filter>,
) -> R<Json<Value>> {
    let (mut tx, tenant) = web_consumer(&app, &headers, false).await?;
    let query = filter.q.as_deref().unwrap_or("").trim();
    ensure_api(
        query.chars().count() <= 120,
        "search must be 120 characters or fewer",
    )?;
    let mut rows = sqlx::query_as::<_, Summary>(
        "WITH page AS (
            SELECT b.id,b.name,b.created_at
            FROM consumer_batches b
            WHERE b.tenant=$1 AND (
                $2::uuid IS NULL OR (b.created_at,b.id) <
                    (SELECT p.created_at,p.id FROM consumer_batches p WHERE p.tenant=$1 AND p.id=$2)
            ) AND (
                $3='' OR strpos(lower(COALESCE(b.name,'')), lower($3))>0
                OR strpos(b.id::text, lower($3))>0 OR EXISTS (
                    SELECT 1 FROM consumer_batch_requests r
                    LEFT JOIN submissions s ON s.tenant=r.tenant AND s.request_id=r.request_id
                        AND s.request_hash=r.request_hash
                    WHERE r.tenant=$1 AND r.batch_id=b.id AND (
                        strpos(r.request_id::text, lower($3))>0
                        OR strpos(lower(r.label), lower($3))>0
                        OR strpos(s.response->>'job', lower($3))>0
                        OR strpos(s.response->>'schedule', lower($3))>0
                    )
                )
            )
            ORDER BY b.created_at DESC,b.id DESC LIMIT 26
        )
        SELECT p.id,p.name,p.created_at,count(*) AS total,
            count(*) FILTER (WHERE r.request_hash=s.request_hash AND NOT (s.response ? 'rejected')) AS accepted,
            count(*) FILTER (WHERE r.request_hash=s.request_hash AND s.response ? 'rejected') AS rejected,
            count(*) FILTER (WHERE r.request_hash IS NOT NULL AND s.request_id IS NULL) AS unconfirmed,
            count(*) FILTER (WHERE r.request_hash IS NULL) AS needs_changes,
                count(*) FILTER (WHERE r.request_hash<>s.request_hash AND s.request_hash<>$4) AS conflicts,
                count(*) FILTER (WHERE r.request_hash IS NOT NULL AND s.request_hash=$4) AS withdrawn,
            COALESCE(array_agg(DISTINCT (s.response->>'job')::uuid) FILTER (
                WHERE r.request_hash=s.request_hash AND s.response->>'job' IS NOT NULL
            ), ARRAY[]::uuid[]) AS job_ids
        FROM page p JOIN consumer_batch_requests r ON r.tenant=$1 AND r.batch_id=p.id
        LEFT JOIN submissions s ON s.tenant=r.tenant AND s.request_id=r.request_id
        GROUP BY p.id,p.name,p.created_at ORDER BY p.created_at DESC,p.id DESC",
    )
    .bind(tenant).bind(filter.before).bind(query).bind(crate::api::WITHDRAWN_SUBMISSION)
    .fetch_all(&mut *tx.db).await?;
    let next_before = (rows.len() > PAGE_SIZE).then(|| rows[PAGE_SIZE - 1].id);
    rows.truncate(PAGE_SIZE);
    let ids: HashSet<_> = rows
        .iter()
        .flat_map(|row| row.job_ids.iter().copied())
        .collect();
    let jobs = if ids.is_empty() {
        HashMap::new()
    } else {
        sqlx::query_as::<_, JobFlags>(include_str!("batch_job_flags.sql"))
            .bind(tenant)
            .bind(ids.into_iter().collect::<Vec<_>>())
            .fetch_all(&mut *tx.db)
            .await?
            .into_iter()
            .map(|job| (job.id, job))
            .collect()
    };
    tx.commit().await?;
    let receipts: Vec<_> = rows
        .into_iter()
        .map(|receipt| {
            let mut execution = ExecutionSummary {
                jobs: receipt.job_ids.len(),
                ..Default::default()
            };
            for id in &receipt.job_ids {
                match jobs.get(id) {
                    Some(job) => {
                        execution.in_progress += usize::from(job.in_progress);
                        execution.needs_attention += usize::from(job.needs_attention);
                        execution.ready_to_collect += usize::from(job.ready_to_collect);
                    }
                    None => execution.unavailable += 1,
                }
            }
            HistoryRow { receipt, execution }
        })
        .collect();
    Ok(Json(
        json!({"receipts":receipts,"next_before":next_before,"checked_at":UtcInstant::now()}),
    ))
}

async fn detail(
    State(app): State<App>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> R<Json<Value>> {
    let (mut tx, tenant) = web_consumer(&app, &headers, false).await?;
    let receipt: Option<Value> = sqlx::query_scalar(
        "SELECT jsonb_build_object('id',b.id,'name',b.name,'created_at',b.created_at,
            'records', jsonb_agg(jsonb_build_object(
                'request_id',r.request_id,
                'label',r.label,
                'status', CASE WHEN r.request_hash IS NULL THEN 'needs_changes'
                    WHEN s.request_id IS NULL THEN 'unconfirmed'
                               WHEN s.request_hash=$3 THEN 'withdrawn'
                    WHEN r.request_hash<>s.request_hash THEN 'conflict'
                    WHEN s.response ? 'rejected' THEN 'rejected' ELSE 'accepted' END,
                 'reason', CASE WHEN r.request_hash=s.request_hash THEN s.response->>'rejected' END,
                'job', CASE WHEN r.request_hash=s.request_hash THEN s.response->>'job' END,
                'schedule', CASE WHEN r.request_hash=s.request_hash THEN s.response->>'schedule' END
            ) ORDER BY r.position))
        FROM consumer_batches b JOIN consumer_batch_requests r ON r.tenant=b.tenant AND r.batch_id=b.id
        LEFT JOIN submissions s ON s.tenant=r.tenant AND s.request_id=r.request_id
        WHERE b.tenant=$1 AND b.id=$2 GROUP BY b.tenant,b.id",
    )
    .bind(tenant).bind(id).bind(crate::api::WITHDRAWN_SUBMISSION).fetch_optional(&mut *tx.db).await?;
    let mut receipt: Value =
        receipt.ok_or(Denial(StatusCode::NOT_FOUND, "batch receipt not found"))?;
    if let Some(records) = receipt["records"].as_array_mut() {
        for record in records {
            if let Ok(denial) = db::SubmissionDenial::deserialize(&record["reason"]) {
                record["message"] = json!(denial.to_string());
            }
        }
    }
    tx.commit().await?;
    Ok(Json(receipt))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::response::IntoResponse;
    use sqlx::Executor;

    #[tokio::test]
    #[ignore = "uses a disposable PostgreSQL schema in DATABASE_URL"]
    async fn batch_history_binds_rejections_to_the_same_account_and_request() -> anyhow::Result<()>
    {
        let (primary, schema, app, _) = crate::qualification::test_database().await?;
        let tenant = Uuid::new_v4();
        let other = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO accounts(id,name) VALUES($1,'batch owner'),($2,'other batch reader')",
        )
        .bind(tenant)
        .bind(other)
        .execute(&app.pg)
        .await?;
        let mut credentials = Vec::new();
        for account in [tenant, other] {
            let token = digest(Uuid::new_v4().as_bytes());
            sqlx::query("INSERT INTO tokens(digest,account,scope,expires) VALUES($1,$2,'consumer',now()+interval '30 minutes')")
                .bind(digest(token.as_bytes())).bind(account).execute(&app.pg).await?;
            let mut headers = HeaderMap::new();
            headers.insert("authorization", format!("Bearer {token}").parse()?);
            credentials.push(headers);
        }

        let id = Uuid::new_v4();
        let [accepted, rejected, uncertain, invalid, conflict, withdrawn] =
            std::array::from_fn(|_| Uuid::new_v4());
        let hash = digest(b"original request");
        let requests = [accepted, rejected, uncertain, invalid, conflict, withdrawn]
            .into_iter()
            .map(|request_id| BatchRequest {
                request_id,
                request_hash: (request_id != invalid).then(|| hash.clone()),
                label: None,
            })
            .collect();
        let registered = register(
            State(app.clone()),
            credentials[0].clone(),
            Path(id),
            Json(Manifest {
                name: None,
                requests,
            }),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(registered["id"], json!(id));
        let another_hash = digest(b"different request");
        for (request, request_hash, response) in [
            (accepted, hash.as_str(), json!({"schedule":Uuid::new_v4()})),
            (
                rejected,
                &hash,
                json!({"rejected":"dispatch_profile_unavailable"}),
            ),
            (
                conflict,
                &another_hash,
                json!({"rejected":"missing_inputs"}),
            ),
            (
                withdrawn,
                crate::api::WITHDRAWN_SUBMISSION,
                json!({"withdrawn":true}),
            ),
        ] {
            sqlx::query("INSERT INTO submissions(tenant,request_id,request_hash,response) VALUES($1,$2,$3,$4)")
                .bind(tenant).bind(request).bind(request_hash).bind(response).execute(&app.pg).await?;
        }

        let receipt = detail(State(app.clone()), credentials[0].clone(), Path(id))
            .await
            .unwrap()
            .0;
        let rows = receipt["records"].as_array().unwrap();
        let states: Vec<_> = rows
            .iter()
            .map(|row| row["status"].as_str().unwrap())
            .collect();
        assert_eq!(
            states,
            [
                "accepted",
                "rejected",
                "unconfirmed",
                "needs_changes",
                "conflict",
                "withdrawn"
            ]
        );
        assert_eq!(rows[1]["reason"], "dispatch_profile_unavailable");
        assert_eq!(
            rows[1]["message"],
            db::SubmissionDenial::DispatchProfileUnavailable.to_string()
        );
        assert!(rows[1]["job"].is_null() && rows[1]["schedule"].is_null());
        assert!(rows[4]["reason"].is_null() && rows[4]["message"].is_null());
        assert!(rows[5]["reason"].is_null() && rows[5]["job"].is_null());

        let listed = list(
            State(app.clone()),
            credentials[0].clone(),
            Query(Filter {
                q: None,
                before: None,
            }),
        )
        .await
        .unwrap()
        .0;
        let row = &listed["receipts"][0];
        assert_eq!(
            [
                "total",
                "accepted",
                "rejected",
                "unconfirmed",
                "needs_changes",
                "conflicts",
                "withdrawn"
            ]
            .map(|key| row[key].as_u64().unwrap()),
            [6, 1, 1, 1, 1, 1, 1]
        );
        let foreign = detail(State(app.clone()), credentials[1].clone(), Path(id))
            .await
            .unwrap_err()
            .into_response();
        assert_eq!(foreign.status(), StatusCode::NOT_FOUND);

        app.pg.close().await;
        primary
            .execute(format!("DROP SCHEMA {schema} CASCADE").as_str())
            .await?;
        Ok(())
    }
}
