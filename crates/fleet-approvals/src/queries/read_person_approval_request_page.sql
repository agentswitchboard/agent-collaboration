SELECT requests.approval_row_id, requests.organization_id, requests.machine_id, requests.enrollment_id,
       requests.router_run_id, requests.request_id, requests.record_state, requests.ended_at
FROM approval_lifecycle_requests AS requests
LEFT JOIN approval_requests AS provenance ON provenance.approval_row_id = requests.approval_row_id
WHERE requests.organization_id = ?1
  AND (?2 = '' OR requests.request_id < ?2)
  AND (?3 = 1 OR requests.record_state = 'waiting')
  AND CASE WHEN ?5 = 1
      THEN requests.record_state = 'ended' AND requests.ended_at IS NOT NULL
           AND (?4 IS NULL OR requests.ended_at <= ?4)
      ELSE requests.record_state <> 'ended' OR requests.ended_at IS NULL
           OR (?4 IS NOT NULL AND requests.ended_at > ?4)
  END
  AND EXISTS (
      SELECT 1 FROM approval_request_destinations AS destination
      WHERE destination.approval_row_id = requests.approval_row_id
        AND destination.organization_id = requests.organization_id
        AND destination.destination_kind = 'people'
  )
  -- Only workspaces the person may approve in (D123), filtered before the page limit. A row
  -- without provenance stays selected so its decode fails corrupt (D120).
  AND (provenance.approval_row_id IS NULL
       OR provenance.workspace_id IN (SELECT value FROM json_each(?7)))
  -- One requesting session when asked, also before the page limit.
  AND (?8 IS NULL OR requests.holder_session_id = ?8)
  AND (?9 = '' OR requests.machine_id = ?9)
ORDER BY CASE WHEN ?5 = 1 THEN requests.ended_at END DESC, requests.request_id DESC
LIMIT ?6
