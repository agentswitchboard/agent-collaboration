SELECT t.thread_id, t.title, t.state, t.post_count, t.last_post_at,
       t.last_post_preview, t.last_activity_at_ms,
       (SELECT json_group_array(m.actor_identity_id) FROM (SELECT actor_identity_id
          FROM workspace_thread_members WHERE thread_id = t.thread_id AND left_at IS NULL
          ORDER BY thread_member_id) m) AS seated
FROM workspace_threads t
WHERE (t.last_activity_at_ms, t.thread_id) < (?1, ?2)
ORDER BY t.last_activity_at_ms DESC, t.thread_id DESC
LIMIT ?3
