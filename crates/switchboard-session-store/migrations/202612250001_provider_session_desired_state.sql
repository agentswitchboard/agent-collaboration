-- Only a confirmed permanent end means Archived. An enrollment ending
-- leaves the Central session portable. Malformed rows fail Rust decoding.
ALTER TABLE provider_session_records ADD COLUMN desired_state TEXT NOT NULL DEFAULT 'open';
ALTER TABLE provider_session_records ADD COLUMN closed_at_ms INTEGER;

UPDATE provider_session_records
SET desired_state = 'archived'
WHERE registration_phase = 'ended'
  AND central_session_id IS NOT NULL
  AND CASE WHEN json_valid(central_settlement_json) THEN
    json_extract(central_settlement_json, '$.state') = 'ended'
    AND json_extract(central_settlement_json, '$.cause.kind') = 'endedForGood'
  END;

CREATE INDEX provider_session_records_unsettled
    ON provider_session_records (updated_at_ms, target_session_id)
    WHERE registration_phase IN ('launched', 'registered');

CREATE INDEX provider_session_records_by_endpoint_updated
    ON provider_session_records (target_service_id, target_endpoint_id, updated_at_ms DESC, target_session_id ASC);

CREATE INDEX provider_session_records_closed_by_enrollment
    ON provider_session_records (
        CASE WHEN json_valid(registration_attachment_json)
            THEN json_extract(registration_attachment_json, '$.enrollment_id') END,
        target_session_id
    ) WHERE registration_phase = 'registered' AND desired_state = 'closed';
