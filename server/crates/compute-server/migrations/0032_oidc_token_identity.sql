ALTER TABLE oidc_identities ADD UNIQUE (issuer, subject, account);

ALTER TABLE tokens ADD COLUMN oidc_issuer text;
ALTER TABLE tokens ADD COLUMN oidc_subject text;

ALTER TABLE tokens ADD CONSTRAINT tokens_oidc_source CHECK (
    (oidc_issuer IS NULL AND oidc_subject IS NULL) OR
    (oidc_issuer IS NOT NULL AND oidc_subject IS NOT NULL AND
     scope = 'consumer' AND password_generation IS NULL)
);

ALTER TABLE tokens ADD CONSTRAINT tokens_oidc_identity
    FOREIGN KEY (oidc_issuer, oidc_subject, account)
    REFERENCES oidc_identities (issuer, subject, account) ON DELETE CASCADE;

CREATE INDEX tokens_oidc_identity_lookup ON tokens (oidc_issuer, oidc_subject, account)
    WHERE oidc_issuer IS NOT NULL;
