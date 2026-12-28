//! Shared rows for the pre-0039 Central store and the indexed alarm on both hosts.
pub const OPEN_WINDOW: &str = "INSERT INTO mail_notification_windows VALUES
    ('019f0000-0000-7000-8200-000000000001','019f0000-0000-7000-8200-000000000002',
     '1970-01-01T00:00:00.000Z','1970-01-01T00:15:00.000Z','1970-01-01T00:00:00.000Z','1970-01-01T00:00:00.000Z')";

pub const OPEN_ITEM: &str = "INSERT INTO mail_notification_window_items
    SELECT '019f0000-0000-7000-8200-000000000003',window_id,'019f0000-0000-7000-8200-000000000004',
           '019f0000-0000-7000-8200-000000000005','019f0000-0000-7000-8200-000000000006',created_at,updated_at
    FROM mail_notification_windows";

pub const DUE_ENTRY: &str = "INSERT INTO engine_due_entries
    SELECT '019f0000-0000-7000-8200-000000000007','notice_window','item',window_id,900000,900000,1200000,created_at,updated_at
    FROM mail_notification_windows";

pub const WAITING: &str = "INSERT INTO engine_work_attempts
    SELECT '019f0000-0000-7000-8200-000000000008','notice_window',window_id,'failing',1,
           '1970-01-01T00:20:00.000Z','corrupt_row','effective_due_ms',created_at,updated_at,NULL,created_at,updated_at
    FROM mail_notification_windows";

pub const OPEN_ROWS: &str = "SELECT w.*,i.*,d.*,a.* FROM mail_notification_windows w
    JOIN mail_notification_window_items i USING(window_id)
    JOIN engine_due_entries d ON d.work_kind='notice_window' AND d.entry_role='item' AND d.subject_key=w.window_id
    JOIN engine_work_attempts a ON a.machine_kind=d.work_kind AND a.subject_key=d.subject_key";

pub const FRACTIONAL: &str = "UPDATE engine_due_entries SET effective_due_ms=900000.25 WHERE work_kind='notice_window' AND entry_role='item'";
pub const RETRY_BEFORE_FRACTION: &str = "UPDATE engine_work_attempts SET next_try_at='1970-01-01T00:10:00.000Z' WHERE subject_key='019f0000-0000-7000-8200-000000000001'";
pub const RETIRE: &str = "UPDATE engine_work_attempts SET state='retired',next_try_at=NULL,retired_at=updated_at WHERE subject_key='019f0000-0000-7000-8200-000000000001'";
pub const CLEAR: &str =
    "DELETE FROM engine_work_attempts WHERE subject_key='019f0000-0000-7000-8200-000000000001'";

pub const UNRELATED_FAILURES: &str = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<?1)
    INSERT INTO engine_work_attempts
    SELECT printf('019f0000-0000-7000-8300-%012x',i),'notice_window',printf('019f0000-0000-7000-8400-%012x',i),
           'failing',1,'1970-01-01T00:05:00.000Z','corrupt_row','due_at',
           '1970-01-01T00:00:00.000Z','1970-01-01T00:00:00.000Z',NULL,'1970-01-01T00:00:00.000Z','1970-01-01T00:00:00.000Z'
    FROM n";
