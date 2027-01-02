UPDATE approval_owner_decision_proposals
SET draft_json=json_replace(draft_json,'$.body',''),updated_at=?1
WHERE entry_id=?2 AND workspace_id=?3 AND json_type(draft_json,'$.body')='text'
