UPDATE actor_session_reattachment_authorizations
SET state='consumed', consumed_at=?, updated_at=?
WHERE authorization_id=? AND state='issued'
