CREATE INDEX database_table_history ON outbox ((data->>'table'),id DESC)
    WHERE kind IN ('console.database_row_added','console.database_row_deleted',
                   'console.database_change_rejected','console.database_table_viewed');
