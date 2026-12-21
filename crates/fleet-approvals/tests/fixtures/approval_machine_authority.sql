-- NativeApprovalStoreFixture::open_fresh already grants the enrolled owner
-- workspace_manager. Registration also requires active Sign-in standing.
INSERT INTO signin_authorization_floors (
    id, minimum_revision, state, permission_policy_digest, request_reject_through_ms,
    created_at, updated_at
) VALUES (
    '019ac19f-aa00-7000-8000-00000000a100', 1, 'active', 'cae0eb3716ec9729e3f61674ef53306e0ac7119f626d93e01ec205fd79d30d7bd1dcede94530a6b1c094d6d2dacfd1089a99941ac76db009911a24011ad2bf4d', 0, 1, 1
);

INSERT INTO signin_person_authorization_floors (
    id, organization_id, person_id, minimum_revision, state, created_at, updated_at
) VALUES (
    '019ac19f-aa00-7000-8000-00000000a182', '019ac19f-aa00-7000-8000-00000000a100',
    '019ac19f-aa00-7000-8000-00000000000b', 1, 'active', 1, 1
);

INSERT INTO login_machines (
    machine_id, label, state, enrollment_generation, created_at, updated_at
) VALUES (
    '019ac19f-aa00-7000-8000-00000000a101', 'Fixture machine', 'enrolled', 1,
    '1970-01-01T00:00:00.000Z', '1970-01-01T00:00:00.000Z'
);

INSERT INTO login_machine_approvals (
    approval_id, request_id, machine_id, label, allowed_workspaces, state,
    approved_by_person_id, permission_checked, base_generation, code_expires_at,
    machine_client_id, last_grant_at, created_at, updated_at
) VALUES (
    '019ac19f-aa00-7000-8000-00000000a102', '019ac19f-aa00-7000-8000-00000000a160',
    '019ac19f-aa00-7000-8000-00000000a101', 'Fixture machine', '[]', 'enrolled',
    '019ac19f-aa00-7000-8000-00000000000b', 'machine:enroll', 0, '1970-01-01T00:00:00.000Z',
    '019ac19f-aa00-7000-8000-00000000a102', '1970-01-01T00:00:00.000Z',
    '1970-01-01T00:00:00.000Z', '1970-01-01T00:00:00.000Z'
);

INSERT INTO login_machine_allowances (
    allowance_id, machine_id, workspace_id, state, change_request_id, change_origin,
    created_at, updated_at
) VALUES (
    '019ac19f-aa00-7000-8000-00000000a1f1', '019ac19f-aa00-7000-8000-00000000a101',
    '019ac19f-aa00-7000-8000-00000000a1f0', 'active', 'fixture', 'person',
    '1970-01-01T00:00:00.000Z', '1970-01-01T00:00:00.000Z'
);
