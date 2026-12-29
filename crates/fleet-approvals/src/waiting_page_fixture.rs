//! The two hosts exercise the production page selection on identical index populations.
pub const WAITING: &str = include_str!("queries/read_person_waiting_approval_request_page.sql");
pub const EXPLAIN_WAITING: &str = concat!(
    "EXPLAIN QUERY PLAN ",
    include_str!("queries/read_person_waiting_approval_request_page.sql")
);
pub const ALL: &str = include_str!("queries/read_person_approval_request_page.sql");
pub const ORGANIZATION: &str = "019a0000-0000-7000-8000-000000000001";
pub const WORKSPACES: &str = r#"["019a0000-0000-7000-8000-000000000002"]"#;
pub const WORKSPACE: &str =
    "INSERT INTO directory_workspaces(workspace_id,name,state,created_at,updated_at)
    VALUES('019a0000-0000-7000-8000-000000000002','Approvals','active','2026-12-01','2026-12-01')";
pub const REQUESTS: &str = "WITH RECURSIVE ids(i) AS (SELECT CAST(?1 AS INTEGER) UNION ALL
    SELECT i+1 FROM ids WHERE i<CAST(?2 AS INTEGER))
    INSERT INTO approval_lifecycle_requests (approval_row_id,organization_id,machine_id,enrollment_id,
        router_run_id,request_id,contents_digest,record_state,deadline_ms,ended_at,created_at,updated_at)
    SELECT printf('019a0000-0000-7000-8100-%012x',i),'019a0000-0000-7000-8000-000000000001',
        '019a0000-0000-7000-8000-000000000003','019a0000-0000-7000-8000-000000000004',
        '019a0000-0000-7000-8000-000000000005',printf('019a0000-0000-7000-8200-%012x',i),
        'fixture',CASE WHEN i<=3 THEN 'waiting' ELSE 'ended' END,1800000000000,
        CASE WHEN i>3 THEN '2026-12-01T00:00:00Z' END,'2026-12-01','2026-12-01' FROM ids";
pub const PROVENANCE: &str = "INSERT INTO approval_requests (approval_row_id,workspace_id,origin_kind,machine_id,created_at,updated_at)
    SELECT approval_row_id,'019a0000-0000-7000-8000-000000000002','machine_session',machine_id,created_at,updated_at
    FROM approval_lifecycle_requests WHERE approval_row_id BETWEEN printf('019a0000-0000-7000-8100-%012x',?1) AND printf('019a0000-0000-7000-8100-%012x',?2)";
pub const DESTINATIONS: &str = "INSERT INTO approval_request_destinations
    (approval_destination_id,approval_row_id,organization_id,request_id,destination_kind,created_at,updated_at)
    SELECT replace(approval_row_id,'-8100-','-8300-'),approval_row_id,organization_id,request_id,'people',created_at,updated_at
    FROM approval_lifecycle_requests WHERE approval_row_id BETWEEN printf('019a0000-0000-7000-8100-%012x',?1) AND printf('019a0000-0000-7000-8100-%012x',?2)";

pub fn check_plan(plan: &str) {
    assert!(
        plan.contains("USING INDEX approval_requests_waiting_deadline"),
        "{plan}"
    );
    for line in plan.lines() {
        if line.contains("SCAN requests") || line.contains("SCAN approval_lifecycle_requests") {
            assert!(
                line.contains("USING INDEX approval_requests_waiting_deadline"),
                "{line}"
            );
        }
    }
}
