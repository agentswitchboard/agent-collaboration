//! Stored discovery reads the native catalogue without requiring a live backend.
#[cfg(test)]
mod tests {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    use collaboration_client::ClientError;
    use collaboration_mcp::test_support::ServedCollaborationApi;
    use collaboration_protocol::{
        NativeSessionListParams, NativeSessionScope, NativeSessionSource, NativeSessionView,
    };
    use collaboration_runtime::NativeControlBackend;
    use collaboration_runtime::NativeGenerationGate;
    use collaboration_service::ApplicationFixture;
    use serde_json::json;
    use std::{
        os::unix::fs::{DirBuilderExt, PermissionsExt},
        path::PathBuf,
    };

    #[tokio::test]
    async fn stored_inventory_keeps_a_short_title_distinct_from_a_display_name() {
        let root = tempfile::tempdir().unwrap();
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let home = root.path().join("native-home");
        std::fs::create_dir(&home).unwrap();
        let database = home.join("state_5.sqlite");
        let options = sqlx::sqlite::SqliteConnectOptions::new()
            .filename(&database)
            .create_if_missing(true);
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .unwrap();
        sqlx::raw_sql("CREATE TABLE threads (id TEXT PRIMARY KEY, rollout_path TEXT, cwd TEXT, model_provider TEXT, model TEXT, reasoning_effort TEXT, source TEXT, thread_source TEXT, git_branch TEXT, git_origin_url TEXT, name TEXT, title TEXT, preview TEXT, first_user_message TEXT NOT NULL DEFAULT '', created_at_ms INTEGER, updated_at_ms INTEGER, recency_at_ms INTEGER, archived INTEGER); CREATE INDEX idx_threads_updated_at_ms ON threads(updated_at_ms DESC, id DESC);")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO threads (id,cwd,model,name,title,preview,first_user_message,updated_at_ms,recency_at_ms,archived) VALUES ('stored-title-only','/private-fixture-workspace','gpt-5.6-sol',NULL,'Fix the retry path','PRIVATE_BODY','PRIVATE_BODY',1000,1000,0)")
            .execute(&pool)
            .await
            .unwrap();
        pool.close().await;

        let id = "00000000-0000-4000-8000-000000000021";
        let epoch = "00000000-0000-4000-8000-000000000022";
        let endpoint: collaboration_protocol::EndpointRef = serde_json::from_value(json!({
            "serviceId": id,
            "endpointId": "codex-local"
        }))
        .unwrap();
        let description = serde_json::from_value(json!({
            "endpoint": endpoint,
            "label": "Stored title fixture",
            "availability": {"state": "unprobed"},
            "channels": [{
                "kind": "nativeCodex",
                "transport": "unixWebSocket",
                "path": "absent-native.sock",
                "schemaDigest": null,
                "generation": null
            }]
        }))
        .unwrap();
        let identity = ApplicationFixture::new(id, epoch)
            .unwrap()
            .with_endpoints(vec![description])
            .unwrap()
            .with_native_backend(NativeControlBackend {
                account: None,
                endpoint: endpoint.clone(),
                gate: NativeGenerationGate::default(),
                codex_home: home,
            })
            .unwrap();
        let served = ServedCollaborationApi::start(root.path(), (identity).build()).unwrap();
        let client = served.client("stored-title-test").await.unwrap();
        let inventory = client
            .list_sessions(NativeSessionListParams {
                endpoint: endpoint.clone(),
                view: NativeSessionView::Stored,
                scope: NativeSessionScope::Any,
                source: NativeSessionSource::All,
                include_empty_sessions: false,
                query: None,
                page_size: 10,
                cursor: None,
            })
            .await
            .unwrap();
        drop(client);
        served.stop().await.unwrap();

        let session = inventory
            .sessions
            .first()
            .expect("stored row is visible when its first user message exists");
        assert_eq!(session.name, None);
        assert_eq!(session.title, "Fix the retry path");
        assert!(
            collaboration_protocol::SessionDisplayName::try_from(session.title.clone()).is_ok()
        );
    }

    #[tokio::test]
    async fn paged_stored_discovery_preserves_catalogue_and_frame_budget() {
        // Arrange: real read-only native catalogue without a native socket.
        let root = PathBuf::from(format!("/tmp/stored-catalogue-{}", std::process::id()));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&root)
            .unwrap();
        let home = root.join("native-home");
        std::fs::create_dir(&home).unwrap();
        let database = home.join("state_5.sqlite");
        let options = sqlx::sqlite::SqliteConnectOptions::new()
            .filename(&database)
            .create_if_missing(true);
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .unwrap();
        sqlx::raw_sql("CREATE TABLE threads (id TEXT PRIMARY KEY, rollout_path TEXT, cwd TEXT, model_provider TEXT, model TEXT, reasoning_effort TEXT, source TEXT, thread_source TEXT, git_branch TEXT, git_origin_url TEXT, name TEXT, title TEXT, preview TEXT, first_user_message TEXT NOT NULL DEFAULT '', created_at_ms INTEGER, updated_at_ms INTEGER, recency_at_ms INTEGER, archived INTEGER); CREATE INDEX idx_threads_updated_at_ms ON threads(updated_at_ms DESC, id DESC);")
            .execute(&pool).await.unwrap();
        let title = "PRIVATE_TITLE".repeat(60_000);
        for (id, time) in [("stored-b", 2000_i64), ("stored-a", 1000_i64)] {
            sqlx::query("INSERT INTO threads (id,cwd,model,reasoning_effort,name,title,preview,first_user_message,updated_at_ms,archived) VALUES (?, '/private-fixture-workspace', 'gpt-5.6-sol', 'medium', ?, 'PRIVATE_TITLE', 'PRIVATE_BODY', 'PRIVATE_BODY', ?, 0)")
                .bind(id).bind(&title).bind(time).execute(&pool).await.unwrap();
        }
        sqlx::query("INSERT INTO threads (id,cwd,model,name,title,preview,updated_at_ms,archived) VALUES ('stored-empty', '/private-fixture-workspace', 'gpt-5.6-sol', 'Empty session', 'Empty session', '', 500, 0)")
            .execute(&pool).await.unwrap();
        pool.close().await;
        let original_catalog = std::fs::read(&database).unwrap();
        let id = "00000000-0000-4000-8000-000000000001";
        let epoch = "00000000-0000-4000-8000-000000000002";
        let endpoint: collaboration_protocol::EndpointRef =
            serde_json::from_value(json!({"serviceId":id,"endpointId":"codex-local"})).unwrap();
        let description = serde_json::from_value(json!({"endpoint":endpoint,"label":"Stored fixture","availability":{"state":"unprobed"},"channels":[{"kind":"nativeCodex","transport":"unixWebSocket","path":"absent-native.sock","schemaDigest":null,"generation":null}]})).unwrap();
        let identity = ApplicationFixture::new(id, epoch)
            .unwrap()
            .with_endpoints(vec![description])
            .unwrap()
            .with_native_backend(NativeControlBackend {
                account: None,
                endpoint: endpoint.clone(),
                gate: NativeGenerationGate::default(),
                codex_home: home.clone(),
            })
            .unwrap();
        let served = ServedCollaborationApi::start(&root, (identity).build()).unwrap();
        let client = served.client("stored-catalogue-test").await.unwrap();
        let request = |cursor| NativeSessionListParams {
            endpoint: endpoint.clone(),
            view: NativeSessionView::Stored,
            scope: collaboration_protocol::NativeSessionScope::Any,
            source: collaboration_protocol::NativeSessionSource::All,
            include_empty_sessions: false,
            query: None,
            page_size: 100,
            cursor,
        };
        // Act: page from the catalogue through the public SDK.
        let first = client.list_sessions(request(None)).await.unwrap();
        let second = client
            .list_sessions(request(first.next_cursor.clone()))
            .await
            .unwrap();
        // Cursor mutations must not silently restart paging from its first row.
        let cursor = first.next_cursor.as_ref().unwrap();
        let mut malformed: serde_json::Value =
            serde_json::from_slice(&URL_SAFE_NO_PAD.decode(cursor).unwrap()).unwrap();
        malformed["stored_id"] = serde_json::Value::Null;
        let invalid_cursor = client
            .list_sessions(request(Some(
                URL_SAFE_NO_PAD.encode(serde_json::to_vec(&malformed).unwrap()),
            )))
            .await;
        let changed_filter_client = served.client("stored-catalogue-test").await.unwrap();
        let changed_empty_filter = changed_filter_client
            .list_sessions(NativeSessionListParams {
                endpoint: endpoint.clone(),
                view: NativeSessionView::Stored,
                scope: collaboration_protocol::NativeSessionScope::Any,
                source: collaboration_protocol::NativeSessionSource::All,
                include_empty_sessions: true,
                query: None,
                page_size: 100,
                cursor: first.next_cursor.clone(),
            })
            .await;
        drop(changed_filter_client);
        drop(client);
        served.stop().await.unwrap();
        let unchanged_catalog = std::fs::read(&database).unwrap();
        std::fs::remove_file(database).unwrap();
        std::fs::remove_dir(home).unwrap();
        std::fs::remove_dir(root).unwrap();
        // Assert: the catalogue rows retain their order and content across the page boundary.
        assert_eq!(
            String::from(first.sessions.first().unwrap().target.session_id.clone()),
            "stored-b"
        );
        assert_eq!(
            String::from(second.sessions.first().unwrap().target.session_id.clone()),
            "stored-a"
        );
        assert_eq!(
            first.sessions.len(),
            1,
            "page must shrink to its frame budget"
        );
        assert_eq!(second.sessions.len(), 1);
        assert!(
            first
                .sessions
                .iter()
                .chain(&second.sessions)
                .all(|session| String::from(session.target.session_id.clone()) != "stored-empty"),
            "an upstream empty-string first_user_message must be hidden by default"
        );
        assert_eq!(
            first.sessions.first().unwrap().name.as_deref(),
            Some(title.as_str())
        );
        assert_eq!(
            second.sessions.first().unwrap().name.as_deref(),
            Some(title.as_str())
        );
        assert_eq!(first.sessions.first().unwrap().title, "PRIVATE_TITLE");
        assert_eq!(second.sessions.first().unwrap().title, "PRIVATE_TITLE");
        assert!(second.next_cursor.is_none());
        assert_eq!(original_catalog, unchanged_catalog);
        assert!(matches!(
            invalid_cursor,
            Err(ClientError::Rejected { code: -32602, .. })
        ));
        assert!(matches!(
            changed_empty_filter,
            Err(ClientError::Rejected { code: -32602, .. })
        ));
    }

    /// Pages one stored listing to exhaustion through the real Control service.
    ///
    /// Returns every page in order so a caller can assert both the row content and that
    /// paging never loses a row across a cursor boundary.
    async fn stored_listing_pages(
        root: &std::path::Path,
        scope: collaboration_protocol::NativeSessionScope,
        source: collaboration_protocol::NativeSessionSource,
        query: Option<&str>,
        page_size: u32,
    ) -> Vec<collaboration_protocol::NativeSessionListResult> {
        let home = root.join("native-home");
        let id = "00000000-0000-4000-8000-000000000011";
        let epoch = "00000000-0000-4000-8000-000000000012";
        let endpoint: collaboration_protocol::EndpointRef =
            serde_json::from_value(json!({"serviceId":id,"endpointId":"codex-local"})).unwrap();
        let description = serde_json::from_value(json!({"endpoint":endpoint,"label":"Scoped fixture","availability":{"state":"unprobed"},"channels":[{"kind":"nativeCodex","transport":"unixWebSocket","path":"absent-native.sock","schemaDigest":null,"generation":null}]})).unwrap();
        let identity = ApplicationFixture::new(id, epoch)
            .unwrap()
            .with_endpoints(vec![description])
            .unwrap()
            .with_native_backend(NativeControlBackend {
                account: None,
                endpoint: endpoint.clone(),
                gate: NativeGenerationGate::default(),
                codex_home: home,
            })
            .unwrap();
        let served = ServedCollaborationApi::start(root, (identity).build()).unwrap();
        let client = served.client("scoped-listing-test").await.unwrap();
        let mut pages = Vec::new();
        let mut cursor = None;
        loop {
            let page = client
                .list_sessions(NativeSessionListParams {
                    endpoint: endpoint.clone(),
                    view: NativeSessionView::Stored,
                    scope: scope.clone(),
                    source,
                    include_empty_sessions: false,
                    query: query.map(str::to_owned),
                    page_size,
                    cursor: cursor.take(),
                })
                .await
                .unwrap();
            cursor = page.next_cursor.clone();
            pages.push(page);
            if cursor.is_none() {
                break;
            }
        }
        drop(client);
        served.stop().await.unwrap();
        pages
    }

    fn session_ids(pages: &[collaboration_protocol::NativeSessionListResult]) -> Vec<String> {
        pages
            .iter()
            .flat_map(|page| page.sessions.iter())
            .map(|session| String::from(session.target.session_id.clone()))
            .collect()
    }

    #[tokio::test]
    async fn stored_listing_applies_repo_scope_source_and_query_and_omits_unknown_effort() {
        // Arrange: a live checkout, its work fork under a different origin, and a subagent.
        let root = PathBuf::from(format!("/tmp/stored-scoped-{}", std::process::id()));
        let _ignored = std::fs::remove_dir_all(&root);
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&root)
            .unwrap();
        let home = root.join("native-home");
        std::fs::create_dir(&home).unwrap();
        let options = sqlx::sqlite::SqliteConnectOptions::new()
            .filename(home.join("state_5.sqlite"))
            .create_if_missing(true);
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .unwrap();
        sqlx::raw_sql("CREATE TABLE threads (id TEXT PRIMARY KEY, rollout_path TEXT, cwd TEXT, model_provider TEXT, model TEXT, reasoning_effort TEXT, source TEXT, thread_source TEXT, git_branch TEXT, git_origin_url TEXT, name TEXT, title TEXT, preview TEXT, first_user_message TEXT NOT NULL DEFAULT '', created_at_ms INTEGER, updated_at_ms INTEGER, recency_at_ms INTEGER, archived INTEGER); CREATE INDEX idx_threads_updated_at_ms ON threads(updated_at_ms DESC, id DESC);")
            .execute(&pool).await.unwrap();
        for (id, cwd, origin, effort, thread_source, name, time) in [
            (
                "in-repo-known-effort",
                "/dev/ai-tools/crates",
                None,
                Some("high"),
                "user",
                "Astra review seat",
                400_i64,
            ),
            (
                "in-repo-unknown-effort",
                "/dev/ai-tools",
                None,
                None,
                "user",
                "Sol review seat",
                300,
            ),
            (
                "in-repo-subagent",
                "/dev/ai-tools",
                None,
                Some("low"),
                "subagent",
                "review worker",
                200,
            ),
            (
                "work-fork",
                "/dev/ai-tools-work",
                Some("https://github.com/shravan/ai-tools-work.git"),
                Some("medium"),
                "user",
                "review seat in the fork",
                100,
            ),
            // A different repository whose origin differs only by letter case. SQLite
            // LIKE admits it; only the canonical predicate on the decoded row rejects it.
            (
                "case-only-origin",
                "/elsewhere/mirror",
                Some("https://github.com/Shravan/AI-Tools.git"),
                Some("medium"),
                "user",
                "review seat in the mirror",
                250,
            ),
        ] {
            sqlx::query("INSERT INTO threads (id,cwd,model,reasoning_effort,source,thread_source,git_origin_url,name,title,first_user_message,updated_at_ms,recency_at_ms,archived) VALUES (?, ?, 'gpt-5.6-sol', ?, 'cli', ?, ?, ?, 'derived', ?, ?, ?, 0)")
                .bind(id).bind(cwd).bind(effort).bind(thread_source).bind(origin).bind(name).bind(format!("first user message for {id}")).bind(time).bind(time)
                .execute(&pool).await.unwrap();
        }
        pool.close().await;
        let scope = collaboration_protocol::NativeSessionScope::Repo {
            live_roots: vec![PathBuf::from("/dev/ai-tools")],
            normalized_origin: Some("github.com/shravan/ai-tools".to_owned()),
            basename: "ai-tools".to_owned(),
            fallback_cwd: None,
        };

        // Act
        let interactive = stored_listing_pages(
            &root,
            scope.clone(),
            collaboration_protocol::NativeSessionSource::Interactive,
            Some("REVIEW"),
            100,
        )
        .await;
        let everything = stored_listing_pages(
            &root,
            scope.clone(),
            collaboration_protocol::NativeSessionSource::All,
            None,
            100,
        )
        .await;
        // One row per page, so every rejected row sits on a cursor boundary.
        let one_at_a_time = stored_listing_pages(
            &root,
            scope,
            collaboration_protocol::NativeSessionSource::All,
            None,
            1,
        )
        .await;

        std::fs::remove_file(home.join("state_5.sqlite")).unwrap();
        std::fs::remove_dir(home).unwrap();
        std::fs::remove_dir(root).unwrap();

        // Assert: the work fork never enters a repository-scoped listing.
        let interactive_ids = session_ids(&interactive);
        assert_eq!(
            interactive_ids,
            ["in-repo-known-effort", "in-repo-unknown-effort"]
        );
        let all_ids = session_ids(&everything);
        assert_eq!(
            all_ids,
            [
                "in-repo-known-effort",
                "in-repo-unknown-effort",
                "in-repo-subagent"
            ],
            "the Control page resolves --repo through the canonical predicate, so neither \
             the work fork nor a case-only origin difference can enter it"
        );
        // Assert: paging one row at a time crosses every rejected row without a gap.
        assert_eq!(
            session_ids(&one_at_a_time),
            all_ids,
            "a page may be short after the predicate rejects a row, but never skip one"
        );
        // Assert: the effort is read, never guessed, and absent when the column is NULL.
        assert_eq!(
            everything[0]
                .sessions
                .iter()
                .map(|session| session.reasoning_effort.clone())
                .collect::<Vec<_>>(),
            [Some("high".to_owned()), None, Some("low".to_owned())]
        );
        let encoded = serde_json::to_value(&everything[0].sessions[1]).unwrap();
        assert!(
            encoded.get("reasoningEffort").is_none(),
            "an unknown effort must be absent, not null"
        );
    }
}
