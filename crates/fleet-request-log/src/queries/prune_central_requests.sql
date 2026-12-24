DELETE FROM runtime_request_log WHERE rowid IN (SELECT rowid FROM runtime_request_log WHERE created_at<=? ORDER BY created_at ASC LIMIT 64)
