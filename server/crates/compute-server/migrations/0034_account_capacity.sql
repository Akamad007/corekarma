-- Keep the discovery audience private and age it independently of peer heartbeats.
ALTER TABLE nodes
    ADD COLUMN capacity_reported_at timestamptz,
    ADD COLUMN offer_accounts uuid[] NOT NULL DEFAULT '{}',
    ADD COLUMN offer_pools text[] NOT NULL DEFAULT '{}',
    ADD COLUMN offer_assets text[] NOT NULL DEFAULT '{}';

CREATE INDEX nodes_offer_accounts ON nodes USING gin(offer_accounts) WHERE NOT revoked AND NOT draining;
