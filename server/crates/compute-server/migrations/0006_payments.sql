CREATE TABLE purchases (
 id uuid PRIMARY KEY, customer uuid NOT NULL REFERENCES accounts, cents bigint NOT NULL CHECK(cents BETWEEN 100 AND 100000),
 session text UNIQUE, payment_intent text UNIQUE, state text NOT NULL DEFAULT 'pending'
);
CREATE TABLE payment_events (
 id text PRIMARY KEY, kind text NOT NULL, object_id text NOT NULL, digest text NOT NULL,
 received timestamptz NOT NULL DEFAULT now(), state text NOT NULL DEFAULT 'received'
);
CREATE TABLE connected_accounts (
 owner_id uuid PRIMARY KEY REFERENCES accounts, stripe_id text UNIQUE NOT NULL,
 transfers_enabled boolean NOT NULL DEFAULT false
);
CREATE TABLE payment_operations (
 id uuid PRIMARY KEY, kind text NOT NULL, account uuid NOT NULL REFERENCES accounts, cents bigint NOT NULL CHECK(cents>0),
 related_id text NOT NULL, external_id text, state text NOT NULL DEFAULT 'requested', created timestamptz NOT NULL DEFAULT now()
);
