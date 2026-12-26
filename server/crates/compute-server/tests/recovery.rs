//! Real PostgreSQL concurrency and recovery checks. Each run owns a private schema.
use anyhow::Result;
use sqlx::{Executor, Row, postgres::PgPoolOptions};
use uuid::Uuid;
#[tokio::test]
#[ignore = "requires DATABASE_URL for an operator-approved disposable PostgreSQL database"]
async fn deadline_fences_once_and_preserves_one_logical_task() -> Result<()> {
    let url = std::env::var("DATABASE_URL")?;
    let root = PgPoolOptions::new()
        .max_connections(1)
        .connect(&url)
        .await?;
    let schema = format!("test_{}", Uuid::new_v4().simple());
    root.execute(format!("CREATE SCHEMA {schema}").as_str())
        .await?;
    let path = schema.clone();
    let pg = PgPoolOptions::new()
        .max_connections(5)
        .after_connect(move |conn, _| {
            let s = format!("SET search_path TO {path}");
            Box::pin(async move {
                conn.execute(s.as_str()).await?;
                Ok(())
            })
        })
        .connect(&url)
        .await?;
    sqlx::migrate!().run(&pg).await?;
    let ids: [Uuid; 7] = std::array::from_fn(|_| Uuid::new_v4());
    let [user, node, occ, job, task, attempt, standby] = ids;
    sqlx::query("INSERT INTO accounts VALUES($1,'owner',false)")
        .bind(user)
        .execute(&pg)
        .await?;
    for n in [node, standby] {
        sqlx::query("INSERT INTO nodes(id,owner_id,fingerprint) VALUES($1,$2,$3)")
            .bind(n)
            .bind(user)
            .bind(n.to_string())
            .execute(&pg)
            .await?;
    }
    sqlx::query("INSERT INTO occurrences(id,schedule_id,scheduled_for,revision,status) VALUES($1,NULL,now(),1,'eligible')")
        .bind(occ)
        .execute(&pg)
        .await?;
    sqlx::query("INSERT INTO jobs(id,tenant,occurrence,definition,deadline) VALUES($1,$2,$3,$4,now()+interval '1 hour')").bind(job).bind(user).bind(occ).bind(serde_json::json!({"max_start_delay_s":600,"retries":0})).execute(&pg).await?;
    sqlx::query("INSERT INTO tasks(id,job,shard,state,fence) VALUES($1,$2,0,'leased',1)")
        .bind(task)
        .bind(job)
        .execute(&pg)
        .await?;
    sqlx::query("INSERT INTO attempts(id,node,task,fence,manifest,state,expires,recover_until) VALUES($1,$2,$3,1,'{}','started',now()+interval '1 hour',now()+interval '3 minutes')").bind(attempt).bind(node).bind(task).execute(&pg).await?;
    let n: i32 = sqlx::query_scalar("SELECT expire_disconnected()")
        .fetch_one(&pg)
        .await?;
    assert_eq!(n, 0);
    sqlx::query("UPDATE attempts SET recover_until=now()-interval '1 second' WHERE id=$1")
        .bind(attempt)
        .execute(&pg)
        .await?;
    let run = || sqlx::query_scalar::<_, i32>("SELECT expire_disconnected()").fetch_one(&pg);
    let (a, b) = tokio::try_join!(run(), run())?;
    assert_eq!(a + b, 1);
    let r = sqlx::query("SELECT * FROM tasks WHERE id=$1")
        .bind(task)
        .fetch_one(&pg)
        .await?;
    assert_eq!(r.get::<String, _>("state"), "queued");
    assert_eq!(r.get::<i64, _>("fence"), 2);
    assert_eq!(r.get::<Uuid, _>("avoid_node"), node);
    assert_eq!(r.get::<Uuid, _>("job"), job);
    let eligible = |n| {
        sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT FROM tasks WHERE id=$1 AND state='queued' AND avoid_node IS DISTINCT FROM $2 AND retry_until>now())").bind(task).bind(n).fetch_one(&pg)
    };
    assert!(!eligible(node).await?);
    assert!(eligible(standby).await?);
    // A late termination acknowledgement cannot change a newer generation.
    let changed = sqlx::query("UPDATE tasks SET state='failed' WHERE id=$1 AND fence=1")
        .bind(task)
        .execute(&pg)
        .await?;
    assert_eq!(changed.rows_affected(), 0);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM journals")
            .fetch_one(&pg)
            .await?,
        0
    );
    pg.close().await;
    root.execute(format!("DROP SCHEMA {schema} CASCADE").as_str())
        .await?;
    Ok(())
}
