-- Keep table history bounded even when the rest of the outbox is large.
-- Build the replacement before dropping the old index, in one SQLx transaction.
CREATE INDEX database_table_history_next ON outbox ((data->>'table'), id DESC)
 WHERE data->>'source' = 'operator_cli'
    OR kind IN ('console.database_row_added','console.database_row_deleted',
                'console.database_row_revoked','console.database_change_rejected','console.database_table_viewed');
DROP INDEX database_table_history;
ALTER INDEX database_table_history_next RENAME TO database_table_history;
