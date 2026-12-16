WITH pending AS MATERIALIZED (
  SELECT * FROM workspace_changes WHERE position > ?1 ORDER BY position ASC LIMIT ?2
),
selected_threads AS MATERIALIZED (
  SELECT DISTINCT thread_id FROM pending WHERE thread_id IS NOT NULL
),
selected_posts AS MATERIALIZED (
  SELECT wp.post_id, wp.thread_id, wp.author, wp.body, wp.addressees
  FROM workspace_posts wp
  WHERE wp.post_id IN (SELECT DISTINCT item_id FROM pending WHERE item_kind = 'post')
),
-- Extract lookup keys only. Keep the stored post intact for the Rust decoder.
-- json_each returns unquoted strings, so guard every nested JSON operation.
addressed_project_roles(project_id, role) AS (
  SELECT DISTINCT
    CASE WHEN je.type = 'object' THEN json_extract(je.value, '$.projectId') END,
    CASE WHEN je.type = 'object' THEN json_extract(je.value, '$.role') END
  FROM selected_posts sp,
       json_each(
         CASE WHEN json_valid(sp.addressees) THEN
           CASE WHEN json_type(sp.addressees) = 'array' THEN sp.addressees ELSE '[]' END
         ELSE '[]' END
       ) je
  WHERE je.type = 'object'
    AND CASE WHEN je.type = 'object' THEN json_extract(je.value, '$.kind') END = 'projectRole'
    AND CASE WHEN je.type = 'object' THEN json_type(je.value, '$.projectId') END = 'text'
    AND CASE WHEN je.type = 'object' THEN json_type(je.value, '$.role') END = 'text'
),
addressed_deliverable_roles(deliverable_id, role) AS (
  SELECT DISTINCT
    CASE WHEN je.type = 'object' THEN json_extract(je.value, '$.deliverableId') END,
    CASE WHEN je.type = 'object' THEN json_extract(je.value, '$.role') END
  FROM selected_posts sp,
       json_each(
         CASE WHEN json_valid(sp.addressees) THEN
           CASE WHEN json_type(sp.addressees) = 'array' THEN sp.addressees ELSE '[]' END
         ELSE '[]' END
       ) je
  WHERE je.type = 'object'
    AND CASE WHEN je.type = 'object' THEN json_extract(je.value, '$.kind') END = 'deliverableRole'
    AND CASE WHEN je.type = 'object' THEN json_type(je.value, '$.deliverableId') END = 'text'
    AND CASE WHEN je.type = 'object' THEN json_type(je.value, '$.role') END = 'text'
)
SELECT * FROM (
  SELECT 'change' AS row_kind,json_object('changeId',c.change_id,'position',c.position,'item',json_object('kind',c.item_kind,'id',c.item_id),'actor',c.actor,'changeKind',c.change_kind,'threadId',c.thread_id,'projectId',c.project_id,'subjectActor',c.subject_actor,'role',c.role,'createdAt',c.created_at) AS payload FROM pending c
  UNION ALL
  SELECT 'thread',json_object('threadId',t.thread_id,'areaId',t.area_id,'title',t.title,'creator',t.creator,'state',t.state) FROM workspace_threads t WHERE t.thread_id IN (SELECT thread_id FROM selected_threads)
  UNION ALL
  SELECT 'member',json_object('threadMemberId',m.thread_member_id,'threadId',m.thread_id,'actorIdentityId',m.actor_identity_id,'role',m.member_role,'notifications',CASE m.notifications WHEN 1 THEN 'on' WHEN 0 THEN 'off' ELSE NULL END,'state',json(CASE WHEN m.left_at IS NULL THEN '{"kind":"joined"}' ELSE json_object('kind','left','at',m.left_at) END)) FROM workspace_thread_members m WHERE m.thread_id IN (SELECT thread_id FROM selected_threads) AND m.left_at IS NULL
  UNION ALL
  SELECT 'post',json_object('postId',sp.post_id,'threadId',sp.thread_id,'author',sp.author,'body',sp.body,'addressees',sp.addressees) FROM selected_posts sp
)
UNION ALL
SELECT * FROM (
  SELECT 'projectRole',json_object('projectRoleId',r.project_role_id,'projectId',r.project_id,'role',r.role,'holder',r.holder,'grantedAt',r.granted_at,'state',json(CASE WHEN r.ended_at IS NULL THEN '{"kind":"active"}' ELSE json_object('kind','ended','at',r.ended_at) END)) FROM addressed_project_roles apr CROSS JOIN workspace_project_roles r ON r.project_id = apr.project_id AND r.role = apr.role WHERE r.ended_at IS NULL
  UNION ALL
  SELECT 'deliverableRole',json_object('deliverableRoleId',r.deliverable_role_id,'deliverableId',r.deliverable_id,'role',r.role,'holder',r.holder,'grantedAt',r.granted_at,'state',json(CASE WHEN r.ended_at IS NULL THEN '{"kind":"active"}' ELSE json_object('kind','ended','at',r.ended_at) END)) FROM addressed_deliverable_roles adr CROSS JOIN workspace_deliverable_roles r ON r.deliverable_id = adr.deliverable_id AND r.role = adr.role WHERE r.ended_at IS NULL
  UNION ALL
  SELECT 'highWater',CAST(COALESCE(MAX(position),0) AS TEXT) FROM workspace_changes
);
