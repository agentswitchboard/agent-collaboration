//! Materialize each read boundary once. Drive the change seek from the small
//! followed set, then load current items only for the unread window.
macro_rules! inbox {
    ($scope:literal,$extra_mark:literal) => {
        concat!(
            r#"WITH followed_threads(thread_id) AS (
                SELECT thread_id FROM workspace_threads WHERE creator=?4 "#,$scope,
            " UNION SELECT thread_id FROM workspace_thread_members
                WHERE actor_identity_id=?4 AND left_at IS NULL AND notifications=1 ",$scope,
            r#"),
            inbox_mark(through) AS MATERIALIZED (
                SELECT COALESCE(MAX(through_position),0) FROM workspace_read_marks
                WHERE actor_identity_id=?4 AND scope='{"kind":"inbox"}'
            ),
            inbox_threads(thread_id,read_after) AS MATERIALIZED (
                SELECT f.thread_id,MAX(?2,inbox_mark.through,COALESCE(m.through_position,0))
                FROM inbox_mark CROSS JOIN followed_threads f
                LEFT JOIN workspace_read_marks m ON m.actor_identity_id=?4
                    AND m.scope=json_object('kind','thread','thread_id',f.thread_id)
            ),
            inbox_changes AS MATERIALIZED (
                SELECT c.* FROM inbox_threads t CROSS JOIN workspace_changes c
                WHERE c.thread_id=t.thread_id AND c.position>t.read_after
                ORDER BY c.position LIMIT ?3
            ),
            view_items(kind,id) AS MATERIALIZED (SELECT item_kind,item_id FROM inbox_changes),
            selected_threads AS MATERIALIZED (SELECT DISTINCT thread_id FROM inbox_changes),
            mark_scopes(scope) AS (
                SELECT '{"kind":"inbox"}'
                UNION ALL SELECT json_object('kind','thread','thread_id',thread_id) FROM selected_threads "#,
                $extra_mark,
            r#" UNION ALL SELECT scope FROM (
                    SELECT scope FROM workspace_read_marks
                    WHERE actor_identity_id=?4 AND scope <> '{"kind":"inbox"}'
                        AND scope NOT LIKE '{"kind":"thread","thread_id":"%"}'
                    LIMIT 1
                )"#,
            ") SELECT * FROM (",
                project_rows!(thread)," WHERE t.thread_id IN (SELECT thread_id FROM selected_threads) UNION ALL ",
                project_rows!(member)," WHERE m.thread_id IN (SELECT thread_id FROM selected_threads)
                    AND m.actor_identity_id=?4 AND m.left_at IS NULL UNION ALL ",
                project_rows!(mark)," WHERE m.actor_identity_id=?4 AND m.scope IN (SELECT scope FROM mark_scopes) UNION ALL ",
                project_rows!(change),
            ") UNION ALL SELECT * FROM (",
                project_rows!(post)," WHERE p.post_id IN (SELECT id FROM view_items WHERE kind='post') UNION ALL ",
                project_rows!(reference)," WHERE r.reference_id IN (SELECT id FROM view_items WHERE kind='reference') UNION ALL ",
                project_rows!(link)," WHERE l.link_id IN (SELECT id FROM view_items WHERE kind='link') UNION ALL ",
                project_rows!(highWater),
            ")"
        )
    };
}

pub(super) const INBOX_WORKSPACE_SQL: &str = inbox!("", "");
pub(super) const INBOX_THREAD_SQL: &str = inbox!(
    " AND thread_id=?5",
    " UNION ALL SELECT json_object('kind','thread','thread_id',?5)"
);
