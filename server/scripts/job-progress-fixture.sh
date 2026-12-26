#!/usr/bin/env bash
# Pipe only to psql -X -v ON_ERROR_STOP=1 on a disposable test database.
set -euo pipefail
cd "$(dirname "$0")/../crates/compute-server"
cat <<'SQL'
BEGIN;
SET LOCAL statement_timeout = '10s';
CREATE SCHEMA progress_fixture;
SET LOCAL search_path = progress_fixture;
SQL
for migration in migrations/*.sql; do
    if [[ $migration == migrations/0076_batch_progress.sql ]]; then
        cat ../../scripts/job-progress-seed.sql
    fi
    cat "$migration"
    echo
done
echo 'PREPARE history(uuid,timestamptz,uuid,text,text,bool,bigint,bool) AS'
cat src/job_history.sql
echo
echo 'PREPARE progress(uuid,uuid[]) AS'
cat src/job_progress.sql
echo
echo 'PREPARE claim_task(uuid,uuid,text[],integer[]) AS'
cat src/claim_task.sql
echo
cat ../../scripts/check-job-progress.sql
