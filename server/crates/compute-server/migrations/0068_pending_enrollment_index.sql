-- The same lookup gates operator and browser issuance and feeds the directory.
CREATE INDEX tokens_pending_enrollment ON tokens (account, expires)
    WHERE scope='enroll' AND NOT consumed;
