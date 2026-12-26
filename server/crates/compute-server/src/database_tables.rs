//! Projections for the operator's table browser. No caller controls SQL identifiers.
//! New tables require review here. New columns appear as metadata only.

use anyhow::{Result, ensure};
use serde_json::{Map, Value, json};
use sqlx::{PgConnection, Row};

const PAGE_SIZE: usize = 25;
pub(super) const MAX_PAGE: u32 = 10_000;

struct Table {
    name: &'static str,
    visible: &'static [&'static str],
    query: &'static str,
}

impl Table {
    fn actions(&self) -> &'static [&'static str] {
        match self.name {
            "pool_members" | "admission_limits" => &["add", "delete"],
            "tokens" | "console_sessions" => &["revoke"],
            _ => &[],
        }
    }
}

// Keep ordering separate from projection: a primary key may be a digest or
// another sensitive value. Cast before serialization to preserve exact numbers.
// Bound even a malformed text value in Postgres, without returning partial keys.
macro_rules! projection {
    ($($column:ident),+) => {
        concat!(
            "SELECT xmin::text",
            $(", CASE WHEN pg_catalog.octet_length(", stringify!($column),
              "::text) <= 512 THEN ", stringify!($column), "::text END",)+
        )
    };
}

macro_rules! table {
    ($name:ident ($($key:ident),+) => $($column:ident),+) => {
        Table {
            name: stringify!($name),
            visible: &[$(stringify!($column)),+],
            query: concat!(
                projection!($($column),+),
                " FROM ", stringify!($name), " ORDER BY ", stringify!($($key),+),
                " LIMIT $1 OFFSET $2"
            ),
        }
    };
    // Apply LIMIT/OFFSET before testing eligibility. Only this page consults
    // the same view as the mutation. The digest stays inside PostgreSQL.
    ($name:ident revoke => $($column:ident),+) => {
        Table {
            name: stringify!($name),
            visible: &[$(stringify!($column)),+],
            query: concat!(
                projection!($($column),+),
                ", EXISTS (SELECT FROM revocable_customer_credentials c",
                " WHERE c.kind = '", stringify!($name), "'",
                " AND c.account = item.account AND c.management_id = item.management_id) AS revocable",
                " FROM (SELECT xmin, digest", $(", ", stringify!($column),)+
                " FROM ", stringify!($name), " ORDER BY digest LIMIT $1 OFFSET $2) AS item",
                " ORDER BY item.digest"
            ),
        }
    };
}

// Public management UUIDs identify records without conveying access. Keep
// personal names, external identities, hashes, proofs and private payloads out.
const TABLES: &[Table] = &[
    table!(_sqlx_migrations(version) => version, installed_on, success, execution_time),
    table!(accounts(id) => id, disabled, last_dispatch),
    table!(admission_limits(tenant) => tenant, outstanding_tasks, schedules),
    table!(artifacts(tenant,sha) => tenant, bytes),
    table!(attempt_evidence(attempt,kind) => attempt, kind, recorded_at),
    table!(attempts(id) => id, node, task, fence, state, expires, recover_until,
        result_until, started_at, result_available_at, result_storage_started_at),
    table!(cash_authorization_gate(singleton) => singleton),
    table!(catalog(name,version) => name, version, revoked),
    table!(connected_accounts(owner_id) => owner_id, transfers_enabled),
    table!(console_invitations(id) => id, created_by, expires, revoked, accepted_by),
    table!(console_passwords(account) => account, scope, window_started, attempts),
    table!(console_sessions revoke => management_id, account, scope, expires, issued_at),
    table!(consumer_batch_requests(tenant,batch_id,position) => tenant, batch_id, position, request_id),
    table!(consumer_batches(tenant,id) => tenant, id, created_at),
    table!(consumer_peer_health(tenant,peer) => tenant, last_seen),
    table!(cpu_tariff_carry(consumer,provider,asset) => consumer, provider, asset, remainder),
    table!(dispatch_fairness(tenant) => tenant, last_dispatch),
    table!(enrollment_receipts(node_id) => node_id),
    table!(gpu_memory_failures(attempt) => attempt, vram_gib, usable_vram_mib, cpu_us,
        gpu_coverage_us, gpu_active_pct_us, recorded_at),
    table!(holds(attempt) => attempt, job, consumer, provider, asset, maximum, charged, state, created),
    table!(job_copy_sources(job) => job, source_job, source_shards),
    table!(jobs(id) => id, tenant, occurrence, created, deadline, cancelled, last_considered,
        pending_reason_code, pending_reason_since),
    table!(journals(id) => id, asset, created),
    table!(node_capacity_approvals(node) => node, arch, approved_by, approved_at),
    table!(node_capacity_challenges(node) => node, expires),
    table!(node_capacity_gpus(uuid) => node, vram_bytes),
    table!(node_capacity_reports(node) => node, reported_at, cpu_matches),
    table!(node_previous_certs(fingerprint) => node, expires),
    table!(node_rotation(node) => node),
    table!(nodes(id) => id, owner_id, revoked, draining, last_seen, capacity_reported_at,
        admission_block, admission_block_at),
    table!(occurrences(id) => id, schedule_id, scheduled_for, revision, status, utc_offset_seconds),
    table!(oidc_identities(issuer,subject) => account),
    table!(onboarding_intents(owner_id) => owner_id, started),
    table!(outbox(id) => id, kind, entity, created),
    table!(payment_events(id) => kind, received, state, tries, next_check),
    table!(payment_operations(id) => id, kind, account, cents, state, created, tries, next_check, order_id),
    table!(pool_members(account,pool) => account, pool),
    table!(purchases(id) => id, customer, cents, state, checkout_started),
    table!(admin_credit_grants(id) => id, account, operator, amount, reason, recorded_at),
    table!(registration_credits(account) => account, node, approved_by, recorded_at),
    table!(result_rendezvous(transfer) => transfer, node, expires),
    table!(schedules(id) => id, tenant, next_at, paused, revision, control_revision),
    table!(submissions(tenant,request_id) => tenant, request_id),
    table!(tasks(id) => id, job, shard, state, fence, accepted, relocations, avoid_node, retry_until),
    table!(tokens revoke => management_id, account, scope, expires, issued_at, consumed),
    table!(transfer_admissions(transfer) => transfer, observed_at),
    table!(transfer_grants(id) => id, attempt, issued_at, kind),
    table!(transfer_receipts(transfer) => transfer, observed_at),
    table!(transfer_source_reports(transfer) => transfer, observed_at),
    table!(transfers(journal) => journal, debit, credit, amount),
    table!(validation_rejections(transfer) => transfer, observed_at),
    table!(wallets(account,asset) => account, asset, balance, held, daily_cap, monthly_cap),
    table!(web_submission_recovery(tenant) => tenant, request_id),
];

pub(super) fn known(table: &str) -> bool {
    TABLES.iter().any(|candidate| candidate.name == table)
}

pub(super) async fn inventory(tx: &mut PgConnection) -> Result<Value> {
    let names: Vec<_> = TABLES.iter().map(|table| table.name).collect();
    let columns: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT c.relname::text, a.attname::text, pg_catalog.format_type(a.atttypid, a.atttypmod)
         FROM pg_catalog.pg_class c
         JOIN pg_catalog.pg_attribute a ON a.attrelid = c.oid
         WHERE c.relnamespace = (SELECT relnamespace FROM pg_catalog.pg_class
                                 WHERE oid = '_sqlx_migrations'::regclass)
           AND c.relname::text = ANY($1::text[]) AND c.relkind = 'r' AND c.relpersistence = 'p'
           AND pg_catalog.pg_table_is_visible(c.oid) AND a.attnum > 0 AND NOT a.attisdropped
         ORDER BY c.oid, a.attnum",
    )
    .bind(names)
    .fetch_all(tx)
    .await?;

    let mut tables = Vec::with_capacity(TABLES.len());
    for table in TABLES {
        let mut fields = Vec::new();
        let mut visible = 0;
        for (_, name, kind) in columns.iter().filter(|(name, _, _)| name == table.name) {
            let redacted = !table.visible.contains(&name.as_str());
            visible += usize::from(!redacted);
            fields.push(json!({"name":name, "type":kind, "redacted":redacted}));
        }
        ensure!(
            visible == table.visible.len(),
            "database projection does not match schema"
        );
        let actions = table.actions();
        tables.push(json!({"name":table.name, "columns":fields, "actions":actions}));
    }
    Ok(json!({"tables":tables}))
}

pub(super) async fn page(tx: &mut PgConnection, table: &str, page: u32) -> Result<Option<Value>> {
    let Some(table) = TABLES.iter().find(|candidate| candidate.name == table) else {
        return Ok(None);
    };
    if !(1..=MAX_PAGE).contains(&page) {
        return Ok(None);
    }
    let records = sqlx::query(table.query)
        .bind(PAGE_SIZE as i64 + 1)
        .bind(i64::from(page - 1) * PAGE_SIZE as i64)
        .fetch_all(tx)
        .await?;
    let mut rows = Vec::with_capacity(PAGE_SIZE);
    for record in records.iter().take(PAGE_SIZE) {
        let mut values = Map::new();
        for (index, &name) in table.visible.iter().enumerate() {
            let cell: Option<String> = record.try_get(index + 1)?;
            values.insert(name.into(), Value::from(cell));
        }
        let version: String = record.try_get(0)?;
        let mut row = json!({"values":values, "version":version});
        if table.actions().contains(&"revoke") && record.try_get::<bool, _>("revocable")? {
            row["revocable"] = Value::Bool(true);
        }
        rows.push(row);
    }
    Ok(Some(
        json!({"rows":rows, "has_more":records.len() > PAGE_SIZE}),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::Executor;
    use std::collections::BTreeSet;

    #[test]
    fn projections_are_unique_and_exclude_private_columns() {
        let mut names = BTreeSet::new();
        for table in TABLES {
            assert!(names.insert(table.name));
            let fields: BTreeSet<_> = table.visible.iter().copied().collect();
            assert_eq!(fields.len(), table.visible.len());
            assert_eq!(
                fields.contains("management_id"),
                matches!(table.name, "tokens" | "console_sessions")
            );
            for private in [
                "digest",
                "credential",
                "verifier",
                "nonce",
                "password_generation",
                "username",
                "password_account",
                "certificate",
                "host_fingerprint",
                "peer",
                "label",
                "issuer",
                "subject",
                "oidc_subject",
                "stripe_id",
                "business_key",
                "output_sha",
            ] {
                assert!(!fields.contains(private), "{}.{}", table.name, private);
            }
        }
    }

    async fn check_credential_rows(tx: &mut PgConnection, account: uuid::Uuid) -> Result<()> {
        let admin = uuid::Uuid::new_v4();
        sqlx::query("INSERT INTO accounts(id,name) VALUES($1,'hidden-admin')")
            .bind(admin)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "INSERT INTO console_passwords(account,scope,verifier)
             VALUES($1,'consumer','hidden-verifier'),($2,'admin','hidden-verifier')",
        )
        .bind(account)
        .bind(admin)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT INTO tokens(digest,account,scope,expires,consumed,password_generation,management_id)
             VALUES
             ('hidden-live',$1,'consumer',now()+interval '1 hour',false,NULL,gen_random_uuid()),
             ('hidden-read',$1,'consumer_read',now()+interval '1 hour',false,NULL,gen_random_uuid()),
             ('hidden-admin',$2,'consumer',now()+interval '1 hour',false,NULL,gen_random_uuid()),
             ('hidden-audit',$1,'audit',now()+interval '1 hour',false,NULL,gen_random_uuid()),
             ('hidden-old',$1,'consumer',now()+interval '1 hour',false,1,gen_random_uuid()),
             ('hidden-used',$1,'consumer',now()+interval '1 hour',true,NULL,gen_random_uuid()),
             ('hidden-expired',$1,'consumer',now(),false,NULL,gen_random_uuid()),
             ('hidden-legacy',$1,'consumer',now()+interval '1 hour',false,NULL,NULL)",
        )
        .bind(account)
        .bind(admin)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "INSERT INTO console_sessions(digest,account,scope,expires,password_account,credential)
             VALUES
             ('hidden-a',$1,'consumer',now()+interval '1 hour',$1,NULL),
             ('hidden-b',$1,'consumer',now()+interval '1 hour',NULL,'hidden-live'),
             ('hidden-c',$2,'admin',now()+interval '1 hour',$2,NULL),
             ('hidden-d',$1,'consumer',now(),$1,NULL),
             ('hidden-e',$1,'consumer',now()+interval '1 hour',NULL,'hidden-old'),
             ('hidden-f',$1,'audit',now()+interval '1 hour',NULL,'hidden-audit'),
             ('hidden-g',$2,'consumer',now()+interval '1 hour',NULL,'hidden-admin')",
        )
        .bind(account)
        .bind(admin)
        .execute(&mut *tx)
        .await?;
        for name in ["tokens", "console_sessions"] {
            let response = page(tx, name, 1).await?.unwrap();
            assert!(!response.to_string().contains("hidden-"));
            let rows = response["rows"].as_array().unwrap();
            assert_eq!(rows.len(), if name == "tokens" { 8 } else { 7 });
            let mut expected: Vec<String> = sqlx::query_scalar(
                "SELECT management_id::text FROM tokens WHERE digest IN ('hidden-live','hidden-read')
                 AND $1='tokens' UNION ALL SELECT management_id::text FROM console_sessions
                 WHERE digest IN ('hidden-a','hidden-b') AND $1='console_sessions'",
            )
            .bind(name)
            .fetch_all(&mut *tx)
            .await?;
            assert_eq!(expected.len(), 2);
            for row in rows {
                if row.get("revocable").is_some() {
                    assert_eq!(row["revocable"], true);
                    assert_eq!(row["values"]["account"], json!(account));
                    let id = row["values"]["management_id"].as_str().unwrap();
                    let index = expected
                        .iter()
                        .position(|candidate| candidate == id)
                        .unwrap();
                    expected.swap_remove(index);
                }
            }
            assert!(expected.is_empty(), "{name}");
        }
        Ok(())
    }

    #[tokio::test]
    #[ignore = "uses a disposable PostgreSQL schema in DATABASE_URL"]
    async fn migrated_database_projections_are_complete_private_and_paged() -> Result<()> {
        let (primary, schema, app, _) = crate::qualification::test_database().await?;
        let mut tx = app.pg.begin().await?;
        let tables: Vec<String> = sqlx::query_scalar(
            "SELECT tablename::text FROM pg_catalog.pg_tables WHERE schemaname = current_schema()",
        )
        .fetch_all(&mut *tx)
        .await?;
        assert_eq!(
            tables.iter().map(String::as_str).collect::<BTreeSet<_>>(),
            TABLES
                .iter()
                .map(|table| table.name)
                .collect::<BTreeSet<_>>()
        );
        tx.execute("ALTER TABLE accounts ADD COLUMN private_note text DEFAULT 'hidden-note'")
            .await?;
        tx.execute("CREATE TABLE unrelated (id int)").await?;
        let inventory = inventory(&mut tx).await?;
        let listed = inventory["tables"].as_array().unwrap();
        assert_eq!(listed.len(), tables.len());
        for table in listed {
            let name = table["name"].as_str().unwrap();
            let actions = match name {
                "pool_members" | "admission_limits" => json!(["add", "delete"]),
                "tokens" | "console_sessions" => json!(["revoke"]),
                _ => json!([]),
            };
            assert_eq!(table["actions"], actions);
            for column in table["columns"].as_array().unwrap() {
                if matches!(column["type"].as_str(), Some("json" | "jsonb" | "bytea")) {
                    assert_eq!(column["redacted"], true, "{name}.{column}");
                }
            }
            if name == "accounts" {
                assert!(
                    table["columns"]
                        .as_array()
                        .unwrap()
                        .contains(&json!({"name":"private_note","type":"text","redacted":true}))
                );
            }
            // Typecheck every static query, including those for empty tables.
            assert!(page(&mut tx, name, 1).await?.is_some());
        }
        for name in [
            "unrelated",
            "pg_class",
            "public.accounts",
            "accounts WHERE true",
        ] {
            assert!(page(&mut tx, name, 1).await?.is_none());
        }
        for number in [0, MAX_PAGE + 1, u32::MAX] {
            assert!(page(&mut tx, "accounts", number).await?.is_none());
        }

        let account: uuid::Uuid = sqlx::query_scalar(
            "INSERT INTO accounts(id,name) VALUES(gen_random_uuid(),'hidden-name') RETURNING id",
        )
        .fetch_one(&mut *tx)
        .await?;
        let accounts = page(&mut tx, "accounts", 1).await?.unwrap();
        assert!(!accounts.to_string().contains("hidden-"));
        assert_eq!(accounts["rows"][0]["values"]["last_dispatch"], Value::Null);
        check_credential_rows(&mut tx, account).await?;
        sqlx::query(
            "INSERT INTO wallets(account,asset,balance) VALUES($1,'promotional',9007199254740993)",
        )
        .bind(account)
        .execute(&mut *tx)
        .await?;
        let wallets = page(&mut tx, "wallets", 1).await?.unwrap();
        assert_eq!(wallets["rows"][0]["values"]["balance"], "9007199254740993");
        sqlx::query(
            "INSERT INTO pool_members(account,pool)
             SELECT $1, 'pool-' || lpad(n::text,2,'0') FROM generate_series(26,1,-1) n",
        )
        .bind(account)
        .execute(&mut *tx)
        .await?;
        let first = page(&mut tx, "pool_members", 1).await?.unwrap();
        let last = page(&mut tx, "pool_members", 2).await?.unwrap();
        assert_eq!(first["rows"].as_array().unwrap().len(), 25);
        assert_eq!(first["has_more"], true);
        assert_eq!(first["rows"][24]["values"]["pool"], "pool-25");
        assert_eq!(last["rows"].as_array().unwrap().len(), 1);
        assert_eq!(last["has_more"], false);
        assert_eq!(
            last["rows"][0]["values"],
            json!({"account":account,"pool":"pool-26"})
        );
        let version: String = sqlx::query_scalar(
            "SELECT xmin::text FROM pool_members WHERE account = $1 AND pool = 'pool-26'",
        )
        .bind(account)
        .fetch_one(&mut *tx)
        .await?;
        assert_eq!(last["rows"][0]["version"], version);
        tx.rollback().await?;
        app.pg.close().await;
        primary
            .execute(format!("DROP SCHEMA {schema} CASCADE").as_str())
            .await?;
        Ok(())
    }
}
