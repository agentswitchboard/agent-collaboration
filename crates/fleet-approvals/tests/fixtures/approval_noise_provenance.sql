-- The neighboring requests have the same exact holder as the source approval.
INSERT INTO approval_requests (
    approval_row_id, workspace_id, origin_kind, machine_id, created_at, updated_at
)
SELECT request.approval_row_id, holder.workspace_id, 'machine_session', request.machine_id,
       request.created_at, request.updated_at
FROM approval_lifecycle_requests AS request
JOIN actor_machine_sessions AS holder ON holder.central_session_id = request.holder_session_id
    AND holder.current_machine_id = request.machine_id AND holder.current_enrollment_id = request.enrollment_id
WHERE request.approval_row_id LIKE '019b0000-0000-7000-8000-%'
