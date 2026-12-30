SELECT requests.approval_row_id, requests.organization_id, requests.machine_id, requests.enrollment_id,
       requests.router_run_id, requests.request_id, requests.record_state, requests.ended_at
FROM approval_lifecycle_requests AS requests INDEXED BY approval_requests_waiting_deadline
LEFT JOIN approval_requests AS provenance ON provenance.approval_row_id = requests.approval_row_id
WHERE requests.record_state = 'waiting'
  AND requests.organization_id = ?1
  AND (?2 = '' OR requests.request_id < ?2)
  AND EXISTS (
      SELECT 1 FROM approval_request_destinations AS destination
      WHERE destination.approval_row_id = requests.approval_row_id
        AND destination.organization_id = requests.organization_id
        AND destination.destination_kind = 'people'
  )
  -- Only workspaces the person may approve in (D123), filtered before the page limit. A row
  -- without provenance stays selected so its decode fails corrupt (D120).
  AND (provenance.approval_row_id IS NULL
       OR provenance.workspace_id IN (SELECT value FROM json_each(?3)))
  -- One requesting session when asked, also before the page limit.
  AND (?4 IS NULL OR requests.holder_session_id = ?4)
  AND (?5 = '' OR requests.machine_id = ?5)
ORDER BY requests.request_id DESC
LIMIT ?6
