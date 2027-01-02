-- 0004 indexed new posts only. Reuse each post's UUIDv7 timestamp, with
-- independent random bits for each index row. Never expand roles to holders.
WITH entries AS (
    SELECT p.post_id, p.created_at, CASE WHEN j.type = 'object' THEN j.value END AS entry
    FROM workspace_posts AS p
    CROSS JOIN json_each(CASE WHEN json_valid(p.addressees) = 1 THEN
        CASE WHEN json_type(p.addressees) = 'array' THEN p.addressees END
    END) AS j
), targets AS (
    SELECT post_id, created_at, entry ->> 'kind' AS kind,
        CASE entry ->> 'kind'
            WHEN 'actor' THEN entry ->> 'actorIdentityId'
            WHEN 'projectRole' THEN entry ->> 'projectId'
            WHEN 'deliverableRole' THEN entry ->> 'deliverableId'
        END AS target,
        CASE WHEN entry ->> 'kind' = 'actor' THEN '' ELSE entry ->> 'role' END AS role,
        (SELECT count(*) FROM json_each(entry)) AS fields
    FROM entries
)
INSERT OR IGNORE INTO workspace_post_addressees
    (post_addressee_id, post_id, target_kind, target_id, target_role, created_at, updated_at)
SELECT substr(post_id, 1, 14) || '7' || substr(lower(hex(randomblob(2))), 2) ||
       '-' || substr('89ab', 1 + (random() & 3), 1) || substr(lower(hex(randomblob(2))), 2) ||
       '-' || lower(hex(randomblob(6))),
       post_id, kind, target, role, created_at, created_at
FROM targets
WHERE ((kind = 'actor' AND fields = 2)
    OR (kind = 'projectRole' AND fields = 3 AND role IN ('lead', 'advisor'))
    OR (kind = 'deliverableRole' AND fields = 3 AND role IN ('implementer', 'verifier', 'reviewer')))
    AND target GLOB '????????-????-7???-[89ab]???-????????????'
    AND length(replace(target, '-', '')) = 32
    AND replace(target, '-', '') NOT GLOB '*[^0-9a-f]*'
    AND post_id GLOB '????????-????-7???-[89ab]???-????????????'
    AND length(replace(post_id, '-', '')) = 32
    AND replace(post_id, '-', '') NOT GLOB '*[^0-9a-f]*';
