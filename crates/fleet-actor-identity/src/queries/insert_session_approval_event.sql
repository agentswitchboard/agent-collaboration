INSERT INTO workspace_governance_events(event_id, workspace_id, actor_kind, actor_person_id, subject_kind, join_request_id, requester_person_id, action, detail_json, created_at, updated_at)
VALUES (?1, ?2, 'person', ?3, 'session_approval', ?4, ?5, 'session_approval_consumed', ?6, ?7, ?8)
