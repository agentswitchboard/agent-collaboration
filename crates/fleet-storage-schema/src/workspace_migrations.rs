//! Approved empty-start schemas, executed by each host's stock SQLx migrator.

pub fn central_migrator() -> sqlx::migrate::Migrator {
    let production = sqlx::migrate!("migrations/central");
    #[cfg(not(feature = "test-support"))]
    return production;
    #[cfg(feature = "test-support")]
    {
        use sqlx_core::{
            migrate::{Migration, MigrationType, Migrator},
            sql_str::SqlStr,
        };
        let mut migrations = production.iter().cloned().collect::<Vec<_>>();
        let version = migrations
            .iter()
            .map(|migration| migration.version)
            .max()
            .unwrap_or(0)
            + 1;
        // Fresh test stores use the same registry as the test-support runtime.
        // Production history is unchanged; the two probe tables are fixtures.
        migrations.push(Migration::new(
            version,
            "engine probe fixture".into(),
            MigrationType::Simple,
            SqlStr::from_static(include_str!(
                "../tests/fixtures/engine_migrations/0001_engine_probe.sql"
            )),
            false,
        ));
        Migrator::with_migrations(migrations)
    }
}
pub fn workspace_migrator() -> sqlx::migrate::Migrator {
    sqlx::migrate!("migrations/workspace")
}

#[cfg(any(test, feature = "test-support"))]
pub const LAST_VERSION_BEFORE_POSITIONS: i64 = 2;

#[cfg(any(test, feature = "test-support"))]
pub fn before_workspace_positions_migrator() -> sqlx::migrate::Migrator {
    sqlx::migrate::Migrator::with_migrations(
        workspace_migrator()
            .iter()
            .filter(|migration| migration.version <= LAST_VERSION_BEFORE_POSITIONS)
            .cloned()
            .collect(),
    )
}

/// The independent KEK ledger and roster shared by both hosts.
pub fn kek_ledger_migrator() -> sqlx::migrate::Migrator {
    sqlx::migrate!("migrations/kek_ledger")
}

#[cfg(any(test, feature = "test-support"))]
pub fn before_organization_roster_migrator() -> sqlx::migrate::Migrator {
    sqlx::migrate::Migrator::with_migrations(
        kek_ledger_migrator()
            .iter()
            .filter(|migration| migration.version <= 1)
            .cloned()
            .collect(),
    )
}

/// Extends a business schema with a deliberately failing upgrade for real-store tests.
#[cfg(feature = "test-support")]
pub fn failing_upgrade(original: sqlx::migrate::Migrator) -> sqlx::migrate::Migrator {
    use sqlx_core::{
        migrate::{Migration, MigrationType, Migrator},
        sql_str::SqlStr,
    };
    let mut migrations = original.iter().cloned().collect::<Vec<_>>();
    let next_version = migrations
        .iter()
        .map(|migration| migration.version)
        .max()
        .unwrap_or(0)
        .saturating_add(1);
    migrations.push(Migration::new(next_version,"fixture failing upgrade".into(),MigrationType::Simple,SqlStr::from_static("CREATE TABLE rollback_probe (probe_id TEXT PRIMARY KEY,created_at TEXT NOT NULL,updated_at TEXT NOT NULL); INSERT INTO missing_migration_fixture_table VALUES (1);"),false));
    Migrator::with_migrations(migrations)
}

/// The Central schema of a release whose last migration was `last`, without test-only probe
/// tables: 37 for v0.1.254, 40 for v0.1.256.
#[cfg(feature = "test-support")]
pub fn released_central_migrator(last: i64) -> sqlx::migrate::Migrator {
    sqlx::migrate::Migrator::with_migrations(
        sqlx::migrate!("migrations/central")
            .iter()
            .filter(|migration| migration.version <= last)
            .cloned()
            .collect(),
    )
}

/// The production Central history before `workspace_members`: 0001..=0027.
/// Real-store tests open it, seed [`SEED_WORKSPACES_BEFORE_MEMBERS`], then
/// reopen with [`central_migrator`] (`workspace-collaboration/DEL-04` V6).
#[cfg(feature = "test-support")]
pub fn before_workspace_members_migrator() -> sqlx::migrate::Migrator {
    sqlx_core::migrate::Migrator::with_migrations(
        sqlx::migrate!("migrations/central")
            .iter()
            .filter(|migration| migration.version <= LAST_VERSION_BEFORE_MEMBERS)
            .cloned()
            .collect(),
    )
}

/// The last production migration before 0028 adds workspace membership.
#[cfg(feature = "test-support")]
pub const LAST_VERSION_BEFORE_MEMBERS: i64 = 27;

/// The workspaces [`SEED_WORKSPACES_BEFORE_MEMBERS`] creates, in id order.
#[cfg(feature = "test-support")]
pub const WORKSPACES_BEFORE_MEMBERS: [&str; 2] = [
    "019f0000-0000-7000-8000-00000000a281",
    "019f0000-0000-7000-8000-00000000a282",
];

/// Two active workspaces as a 0001..=0027 Central stored them: directory
/// rows only, since no membership existed yet. One statement, two rows.
#[cfg(feature = "test-support")]
pub const SEED_WORKSPACES_BEFORE_MEMBERS: &str = "INSERT INTO directory_workspaces (workspace_id,name,state,created_at,updated_at) VALUES ('019f0000-0000-7000-8000-00000000a281','Release','active','2030-03-17T17:00:00.000Z','2030-03-17T17:00:00.000Z'),('019f0000-0000-7000-8000-00000000a282','Research','active','2030-03-17T17:00:00.000Z','2030-03-17T17:00:00.000Z')";

#[cfg(test)]
#[path = "workspace_migrations_test.rs"]
mod tests;

/// The same v2 rows and readback statements travel over both host transports.
#[cfg(any(test, feature = "test-support"))]
pub mod positions_fixture {
    pub const VERSIONS: &str = "SELECT version FROM _sqlx_migrations ORDER BY version";
    pub const PARTIAL_COLUMNS: &str = "SELECT name FROM sqlite_master WHERE type='table' AND name LIKE 'workspace_%' AND sql LIKE '%created_position%'";
    const CHANGE: &str = "INSERT INTO workspace_changes \
        (change_id,position,change_kind,item_kind,item_id,thread_id,actor,created_at,updated_at) \
        VALUES (?,?,?,?,?,NULLIF(?,''),?,?,?)";
    const STAMP: &str = "2026-01-01T00:00:00.000Z";

    pub struct PositionTable {
        pub index: usize,
        pub table: &'static str,
        pub parent: Option<usize>,
        pub item_kind: Option<&'static str>,
        insert: &'static str,
        pub read: &'static str,
        positions: [i64; 2],
    }

    macro_rules! fixture_table {
        ($index:literal,$name:literal,$key:literal,$kind:expr,$parent:expr,$values:literal,$positions:expr) => {
            PositionTable {
                index: $index,
                table: $name,
                parent: $parent,
                item_kind: $kind,
                positions: $positions,
                insert: concat!(
                    "INSERT INTO ",
                    $name,
                    " SELECT ",
                    $values,
                    " FROM (SELECT ? AS pk, ? AS parent_id, ? AS actor, ? AS stamp, ? AS area)"
                ),
                read: concat!(
                    "SELECT ",
                    $key,
                    ",created_position FROM ",
                    $name,
                    " ORDER BY ",
                    $key
                ),
            }
        };
    }

    // Dependency order. Each pair is the expected position in primary-key order.
    pub const TABLES: [PositionTable; 14] = [
        fixture_table!(
            0,
            "workspace_areas",
            "area_id",
            Some("area"),
            None,
            "pk,'Atlas','Planning','open',stamp,stamp",
            [3, 1]
        ),
        fixture_table!(
            1,
            "workspace_projects",
            "project_id",
            Some("project"),
            Some(0),
            "pk,parent_id,'Project','Planning','backlog',stamp,stamp",
            [7, 5]
        ),
        fixture_table!(
            2,
            "workspace_initiatives",
            "initiative_id",
            Some("initiative"),
            None,
            "pk,'Initiative','Planning','backlog',stamp,stamp",
            [11, 9]
        ),
        fixture_table!(
            3,
            "workspace_deliverables",
            "deliverable_id",
            Some("deliverable"),
            Some(1),
            "pk,parent_id,'Release',stamp,stamp",
            [15, 13]
        ),
        fixture_table!(
            4,
            "workspace_issues",
            "issue_id",
            Some("issue"),
            Some(3),
            "pk,parent_id,'Issue','backlog',stamp,stamp",
            [19, 17]
        ),
        fixture_table!(
            5,
            "workspace_threads",
            "thread_id",
            Some("thread"),
            Some(0),
            "pk,parent_id,'Topic',actor,'open',stamp,stamp,1767225600000,1,stamp,'Opening post'",
            [23, 21]
        ),
        fixture_table!(
            6,
            "workspace_posts",
            "post_id",
            Some("post"),
            Some(5),
            "pk,parent_id,actor,'Opening post','[]',stamp,stamp",
            [27, 25]
        ),
        fixture_table!(
            7,
            "workspace_work_log_entries",
            "entry_id",
            Some("workLogEntry"),
            Some(1),
            "pk,parent_id,actor,'Notes','log','current',NULL,NULL,stamp,stamp",
            [31, 29]
        ),
        fixture_table!(
            8,
            "workspace_backlog_items",
            "item_id",
            Some("backlogItem"),
            Some(0),
            "pk,parent_id,'Backlog','Planning',actor,'open',NULL,stamp,stamp",
            [35, 33]
        ),
        fixture_table!(
            9,
            "workspace_item_references",
            "reference_id",
            Some("reference"),
            Some(5),
            "pk,'thread',parent_id,'area',area,NULL,stamp,stamp",
            [39, 37]
        ),
        fixture_table!(
            10,
            "workspace_links",
            "link_id",
            Some("link"),
            Some(5),
            "pk,'thread',parent_id,'https://example.invalid','Plan',NULL,stamp,stamp",
            [43, 41]
        ),
        fixture_table!(
            11,
            "workspace_thread_members",
            "thread_member_id",
            None,
            Some(5),
            "pk,parent_id,actor,'participant',1,NULL,stamp,stamp",
            [1, 2]
        ),
        fixture_table!(
            12,
            "workspace_project_roles",
            "project_role_id",
            None,
            Some(1),
            "pk,parent_id,'lead',actor,stamp,NULL,stamp,stamp",
            [1, 2]
        ),
        fixture_table!(
            13,
            "workspace_deliverable_roles",
            "deliverable_role_id",
            None,
            Some(3),
            "pk,parent_id,'implementer',actor,stamp,NULL,stamp,stamp",
            [1, 2]
        ),
    ];

    pub type SeedStatement = (&'static str, Vec<String>);

    fn row_id(table: usize, row: usize) -> String {
        format!("01890f2e-7b4c-7cc0-98c4-{:012x}", 100 * (table + 1) + row)
    }

    impl PositionTable {
        pub fn id(&self, row: usize) -> String {
            row_id(self.index, row)
        }

        fn actor_id(&self, row: usize) -> String {
            // The first participant is the session admitted by both host fixtures.
            if matches!(
                self.table,
                "workspace_threads" | "workspace_posts" | "workspace_thread_members"
            ) && row != 0
            {
                "01890f2e-7b4c-7cc0-98c4-00004e000011"
            } else {
                "01890f2e-7b4c-7cc0-98c4-00004e000010"
            }
            .to_owned()
        }

        pub fn seed_row(&self, row: usize, parent: usize) -> SeedStatement {
            (
                self.insert,
                vec![
                    self.id(row),
                    row_id(self.parent.unwrap_or(0), parent),
                    self.actor_id(parent),
                    STAMP.to_owned(),
                    row_id(0, 0),
                ],
            )
        }

        pub fn seed_change(
            &self,
            row: usize,
            position: i64,
            kind: &str,
            event: &str,
        ) -> SeedStatement {
            let thread = if matches!(kind, "thread" | "post") {
                row_id(5, row)
            } else {
                String::new()
            };
            (
                CHANGE,
                vec![
                    format!("01890f2e-7b4c-7cc0-98c4-0000{:08x}", position + 10000),
                    position.to_string(),
                    event.to_owned(),
                    kind.to_owned(),
                    self.id(row),
                    thread,
                    self.actor_id(row),
                    STAMP.to_owned(),
                    STAMP.to_owned(),
                ],
            )
        }

        pub fn expected_positions(&self) -> [(String, i64); 2] {
            let [first, second] = self.positions;
            [(self.id(0), first), (self.id(1), second)]
        }
    }

    pub fn populated_workspace() -> Vec<SeedStatement> {
        let mut statements = Vec::new();
        let mut position = 0;
        for table in &TABLES {
            // Physical insertion order opposes primary key order, including all three ranks.
            for row in [1, 0] {
                statements.push(table.seed_row(row, row));
                if let Some(kind) = table.item_kind {
                    for event in [if kind == "post" { "posted" } else { "created" }, "updated"] {
                        position += 1;
                        statements.push(table.seed_change(row, position, kind, event));
                    }
                }
            }
        }
        statements
    }
}
