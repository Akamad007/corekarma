CREATE TABLE node_capacity_challenges (
    node uuid PRIMARY KEY REFERENCES nodes(id),
    nonce uuid NOT NULL,
    expires timestamptz NOT NULL
);

CREATE TABLE node_capacity_reports (
    node uuid PRIMARY KEY REFERENCES nodes(id),
    report_id uuid NOT NULL,
    reported_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    evidence jsonb NOT NULL,
    signed_envelope jsonb NOT NULL,
    cpu_matches boolean NOT NULL
);

CREATE TABLE node_capacity_approvals (
    node uuid PRIMARY KEY REFERENCES nodes(id),
    host_fingerprint text NOT NULL UNIQUE,
    arch text NOT NULL,
    limits jsonb NOT NULL,
    approved_by uuid NOT NULL REFERENCES accounts(id),
    approved_at timestamptz NOT NULL DEFAULT clock_timestamp()
);

CREATE TABLE node_capacity_gpus (
    uuid text PRIMARY KEY,
    node uuid NOT NULL REFERENCES node_capacity_approvals(node) ON DELETE CASCADE,
    model text NOT NULL,
    vram_bytes bigint NOT NULL CHECK(vram_bytes > 0)
);

CREATE VIEW node_capacity_review AS
SELECT n.id AS node, r.report_id, r.reported_at, r.evidence->'offered' AS offered,
    r.evidence->'detected' AS detected, r.evidence->'selected_gpus' AS selected_gpus,
    r.evidence->'detected_gpus' AS detected_gpus, c.limits AS approved,
    CASE
        WHEN COALESCE(jsonb_array_length(r.evidence->'selected_gpus'),0)=0 THEN 'none'
        WHEN EXISTS (
            SELECT 1 FROM jsonb_array_elements_text(r.evidence->'selected_gpus') selected(uuid)
            JOIN node_capacity_gpus gpu USING (uuid) WHERE gpu.node<>n.id
        ) THEN 'duplicate_device'
        WHEN EXISTS (
            SELECT 1 FROM jsonb_array_elements_text(r.evidence->'selected_gpus') selected(uuid)
            WHERE NOT EXISTS (
                SELECT 1 FROM jsonb_array_elements(r.evidence->'detected_gpus') d(device)
                WHERE d.device->>'uuid'=selected.uuid AND d.device->>'kind'='whole'
            )
        ) THEN 'unavailable'
        WHEN EXISTS (
            SELECT 1 FROM jsonb_array_elements(r.evidence->'detected_gpus') d(device)
            WHERE d.device->>'kind'='whole' AND (r.evidence->'selected_gpus') ? (d.device->>'uuid')
              AND NOT EXISTS (
                SELECT 1 FROM node_capacity_gpus g WHERE g.node=n.id
                AND g.uuid=d.device->>'uuid' AND g.model=d.device->>'model'
                AND g.vram_bytes=(d.device->>'vram_bytes')::bigint
              )
        ) THEN 'needs_review'
        ELSE 'matched'
    END AS gpu_review_state,
    CASE
        WHEN r.node IS NULL THEN 'pending_report'
        WHEN r.reported_at<=statement_timestamp()-interval '15 minutes' THEN 'stale'
        WHEN EXISTS (SELECT 1 FROM node_capacity_approvals other
                     WHERE other.node<>n.id AND other.host_fingerprint=(r.evidence->>'host_fingerprint'))
            THEN 'duplicate_host'
        WHEN NOT r.cpu_matches THEN 'mismatch'
        WHEN c.node IS NULL THEN 'needs_review'
        WHEN c.host_fingerprint<>(r.evidence->>'host_fingerprint')
             OR c.arch<>(r.evidence->>'arch') THEN 'identity_changed'
        WHEN (c.limits->>'cpu_millis')::int<(r.evidence#>>'{offered,cpu_millis}')::int
          OR (c.limits->>'ram_mib')::int<(r.evidence#>>'{offered,ram_mib}')::int
          OR (c.limits->>'scratch_mib')::int<(r.evidence#>>'{offered,scratch_mib}')::int
          THEN 'needs_review'
        ELSE 'approved'
    END AS review_state
FROM nodes n LEFT JOIN node_capacity_reports r ON n.id=r.node
LEFT JOIN node_capacity_approvals c ON n.id=c.node;
