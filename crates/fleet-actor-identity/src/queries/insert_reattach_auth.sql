INSERT INTO actor_session_reattachment_authorizations (
    authorization_id,
    operation_id,
    central_session_id,
    target_machine_id,
    target_enrollment_id,
    target_agent_session_id,
    expected_attachment_generation,
    authorized_by_person_id,
    organization_revision,
    person_revision,
    valid_until_ms,
    authorized_membership_generation,
    state,
    consumed_at,
    created_at,
    updated_at
)
VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 'issued', NULL, ?, ?)
