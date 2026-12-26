CREATE INDEX tokens_consumer_quota ON tokens (account, expires)
    WHERE scope = 'consumer' AND NOT consumed;
