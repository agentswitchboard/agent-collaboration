use super::{SqlValue, escape_like_pattern, text};
use workspace_model::{ListCursor, ListOrder, PostScope, SearchQuery, SearchableKind};

macro_rules! post_page {
    ($cursor:expr,$source:literal,$filter:literal,$parents:expr) => {
        ordered_page!(
            $cursor,
            concat!(
                "SELECT 'post',p.post_id,p.created_position FROM ",
                $source,
                $filter
            ),
            "p.created_position",
            concat!(
                project_rows!(post),
                " WHERE p.post_id IN (SELECT id FROM selected)",
                $parents
            )
        )
    };
}

pub(super) fn post_sql(
    cursor: ListCursor,
    scope: &PostScope,
    search: Option<&SearchQuery>,
    args: &mut Vec<SqlValue>,
) -> &'static str {
    macro_rules! scoped {
        ($source:literal,$parents:expr) => {
            if let Some(query) = search {
                args.push(escape_like_pattern(query));
                post_page!(cursor, $source, r" AND p.body LIKE ?5 ESCAPE '\'", $parents)
            } else {
                post_page!(cursor, $source, "", $parents)
            }
        };
    }
    match scope {
        PostScope::Workspace => {
            if let Some(query) = search {
                args.push(escape_like_pattern(query));
                post_page!(
                    cursor,
                    "workspace_posts p WHERE ",
                    r"p.body LIKE ?4 ESCAPE '\'",
                    ""
                )
            } else {
                post_page!(cursor, "workspace_posts p WHERE 1", "", "")
            }
        }
        PostScope::Thread { thread_id } => {
            args.push(text(thread_id));
            scoped!("workspace_posts p WHERE p.thread_id=?4", "")
        }
        PostScope::Area { area_id } => {
            args.push(text(area_id));
            scoped!(
                "workspace_threads t CROSS JOIN workspace_posts p ON p.thread_id=t.thread_id WHERE t.area_id=?4",
                concat!(
                    " UNION ALL ",
                    project_rows!(thread),
                    " WHERE t.thread_id IN (SELECT thread_id FROM workspace_posts WHERE post_id IN (SELECT id FROM selected))"
                )
            )
        }
    }
}

// Keep the predicates identical in the single-kind and merged searches.
// Area descriptions and project descriptions do not qualify in list_rules.
macro_rules! matches_kind {
    (area) => { r"SELECT 'area' AS kind, area_id AS id, created_position AS position FROM workspace_areas WHERE name LIKE ?4 ESCAPE '\'" };
    (initiative) => { r"SELECT 'initiative', initiative_id, created_position FROM workspace_initiatives WHERE (name LIKE ?4 ESCAPE '\' OR description LIKE ?4 ESCAPE '\')" };
    (project) => { r"SELECT 'project', project_id, created_position FROM workspace_projects WHERE title LIKE ?4 ESCAPE '\'" };
}

macro_rules! hydrate_match {
    ($kind:ident,$name:literal,$id:literal) => {
        concat!(
            project_rows!($kind),
            " WHERE ",
            $id,
            " IN (SELECT id FROM selected WHERE kind='",
            $name,
            "')"
        )
    };
}

macro_rules! merged_search {
    ($archive:literal,$bound:literal,$order:literal) => {{
        macro_rules! capped {
            ($source:expr) => {
                concat!(
                    "SELECT * FROM (",
                    $source,
                    $bound,
                    " ORDER BY created_position ",
                    $order,
                    " LIMIT ?3)"
                )
            };
        }
        concat!(
            "WITH selected(kind,id,position) AS MATERIALIZED (",
            capped!(concat!(matches_kind!(area), $archive)),
            " UNION ALL ",
            capped!(matches_kind!(initiative)),
            " UNION ALL ",
            capped!(matches_kind!(project)),
            " ORDER BY position ",
            $order,
            " LIMIT ?3) ",
            hydrate_match!(area, "area", "area_id"),
            " UNION ALL ",
            hydrate_match!(initiative, "initiative", "initiative_id"),
            " UNION ALL ",
            hydrate_match!(project, "project", "project_id"),
            " UNION ALL ",
            listed_rows!(),
            " UNION ALL ",
            project_rows!(highWater)
        )
    }};
}

pub(super) fn items_sql(
    cursor: ListCursor,
    kind: SearchableKind,
    include_archived: bool,
) -> &'static str {
    macro_rules! all_kinds {
        ($archive:literal) => {
            match (cursor.order(), cursor.position()) {
                (ListOrder::NewestFirst, None) => merged_search!($archive, "", "DESC"),
                (ListOrder::OldestFirst, None) => merged_search!($archive, "", "ASC"),
                (ListOrder::NewestFirst, Some(_)) => {
                    merged_search!($archive, " AND created_position < ?2", "DESC")
                }
                (ListOrder::OldestFirst, Some(_)) => {
                    merged_search!($archive, " AND created_position > ?2", "ASC")
                }
            }
        };
    }
    match kind {
        SearchableKind::All if include_archived => all_kinds!(""),
        SearchableKind::All => all_kinds!(" AND state='open'"),
        SearchableKind::Area if include_archived => ordered_page!(
            cursor,
            matches_kind!(area),
            "created_position",
            hydrate_match!(area, "area", "area_id")
        ),
        SearchableKind::Area => ordered_page!(
            cursor,
            concat!(matches_kind!(area), " AND state='open'"),
            "created_position",
            hydrate_match!(area, "area", "area_id")
        ),
        SearchableKind::Initiative => ordered_page!(
            cursor,
            matches_kind!(initiative),
            "created_position",
            hydrate_match!(initiative, "initiative", "initiative_id")
        ),
        SearchableKind::Project => ordered_page!(
            cursor,
            matches_kind!(project),
            "created_position",
            hydrate_match!(project, "project", "project_id")
        ),
    }
}
