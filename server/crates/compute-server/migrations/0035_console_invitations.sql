CREATE TABLE console_invitations (
    id uuid PRIMARY KEY,
    username text NOT NULL UNIQUE,
    digest text NOT NULL UNIQUE,
    created_by uuid NOT NULL REFERENCES accounts,
    expires timestamptz NOT NULL,
    revoked boolean NOT NULL DEFAULT false,
    accepted_by uuid REFERENCES accounts
);
