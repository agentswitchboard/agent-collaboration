//! Model-specific overrides and the session's own toggle against the real
//! migrated Central schema (initiative/D99 amendment).
use super::*;
use crate::keep_warm_model::KeepWarmModelKey;

fn model(name: &str) -> KeepWarmModelKey {
    KeepWarmModelKey::normalize(name).unwrap()
}

fn running(harness: HarnessKind, name: &str) -> KeepWarmSubject {
    KeepWarmSubject {
        model: Some(model(name)),
        ..subject(harness)
    }
}

async fn set_for_model(
    connection: &mut SqliteConnection,
    ids: &mut Ids,
    scope: KeepWarmScope,
    harness: HarnessKind,
    for_model: Option<KeepWarmModelKey>,
    policy: KeepWarmPolicy,
) -> Result<KeepWarmOverride, KeepWarmServiceError> {
    let mut tx = lent(connection);
    KeepWarmService::in_transaction(&mut tx)
        .set_override(
            KeepWarmChange {
                scope,
                harness,
                model: for_model,
                policy,
            },
            &mut Context { now: at(0), ids },
        )
        .await
}

async fn toggle(
    connection: &mut SqliteConnection,
    enabled: bool,
    seconds: i64,
) -> KeepWarmSessionToggle {
    let mut tx = lent(connection);
    KeepWarmService::in_transaction(&mut tx)
        .set_session_toggle(&subject(HarnessKind::Claude).session, enabled, at(seconds))
        .await
        .unwrap()
}

/// The subject's session as Central registers it: its workspace, its actor
/// and its session row, so the toggle's reference to it holds.
async fn register_subject_session(connection: &mut SqliteConnection) {
    let asking = subject(HarnessKind::Claude);
    let at = "2030-01-01T00:00:00.000Z";
    for (sql, binds) in [
        (
            "INSERT INTO directory_workspaces(workspace_id,name,state,created_at,updated_at) VALUES (?,'Workspace','active',?,?)",
            vec![asking.workspace.as_str(), at, at],
        ),
        (
            "INSERT INTO actor_identities(actor_id,actor_kind,created_at,updated_at) VALUES (?,'session',?,?)",
            vec![asking.session.as_str(), at, at],
        ),
        (
            "INSERT INTO actor_machine_sessions(central_session_id,launch_machine_id,launch_enrollment_id,launch_agent_session_id,current_machine_id,current_enrollment_id,current_agent_session_id,attachment_generation,workspace_id,agent_program,session_kind,creator_kind,secret_hash,secret_binding_state,session_state,registered_at,created_at,updated_at) VALUES (?1,?2,?3,'agent',?2,?3,'agent',1,?4,'claude','ordinary','operator','hash','confirmed','active',?5,?5,?5)",
            vec![
                asking.session.as_str(),
                asking.machine.as_str(),
                "019f0000-0000-7000-8000-0000000000e1",
                asking.workspace.as_str(),
                at,
            ],
        ),
    ] {
        let mut statement = sqlx::query(sql);
        for bind in binds {
            statement = statement.bind(bind);
        }
        statement.execute(&mut *connection).await.unwrap();
    }
}

#[tokio::test]
async fn a_model_override_outranks_its_scope_and_applies_only_to_that_model() {
    let mut connection = store().await;
    let mut ids = Ids(0);
    let asking = running(HarnessKind::Cursor, "gpt-5");
    let machine = asking.scope(KeepWarmScopeKind::Machine);
    let workspace = asking.scope(KeepWarmScopeKind::Workspace);
    let cursor_default = resolve(&mut connection, &asking).await;
    assert_eq!(
        (cursor_default.policy, cursor_default.source),
        (KeepWarmPolicy::Disabled, KeepWarmSource::CompiledDefault)
    );

    set_for_model(
        &mut connection,
        &mut ids,
        machine.clone(),
        HarnessKind::Cursor,
        None,
        warm(40, 3),
    )
    .await
    .unwrap();
    let gpt = set_for_model(
        &mut connection,
        &mut ids,
        machine.clone(),
        HarnessKind::Cursor,
        Some(model("GPT-5")),
        warm(20, 2),
    )
    .await
    .unwrap();
    // A broader model override never outranks a narrower harness-wide one.
    set_for_model(
        &mut connection,
        &mut ids,
        workspace,
        HarnessKind::Cursor,
        Some(model("gpt-5")),
        KeepWarmPolicy::Disabled,
    )
    .await
    .unwrap();

    let on_gpt = resolve(&mut connection, &asking).await;
    assert_eq!(on_gpt.policy, warm(20, 2));
    assert_eq!(
        on_gpt.source,
        KeepWarmSource::Override {
            scope: machine.clone(),
            override_id: gpt.override_id.clone(),
            model: Some(model("gpt-5")),
        }
    );
    let on_composer = resolve(&mut connection, &running(HarnessKind::Cursor, "composer-1")).await;
    assert_eq!(on_composer.policy, warm(40, 3));
    assert_eq!(
        resolve(&mut connection, &subject(HarnessKind::Cursor))
            .await
            .policy,
        warm(40, 3),
        "a session that does not report its model gets the harness-wide override"
    );

    let mut tx = lent(&mut connection);
    let cleared = KeepWarmService::in_transaction(&mut tx)
        .clear_override(&machine, &HarnessKind::Cursor, Some(&model("gpt-5")))
        .await
        .unwrap();
    assert_eq!(cleared, KeepWarmCleared::Cleared);
    assert_eq!(resolve(&mut connection, &asking).await.policy, warm(40, 3));
}

#[tokio::test]
async fn setting_a_model_override_again_keeps_its_id_and_a_session_scope_refuses_a_model() {
    let mut connection = store().await;
    let mut ids = Ids(0);
    let asking = running(HarnessKind::Cursor, "gpt-5");
    let org = asking.scope(KeepWarmScopeKind::Organization);
    let first = set_for_model(
        &mut connection,
        &mut ids,
        org.clone(),
        HarnessKind::Cursor,
        Some(model("gpt-5")),
        warm(30, 2),
    )
    .await
    .unwrap();
    let second = set_for_model(
        &mut connection,
        &mut ids,
        org,
        HarnessKind::Cursor,
        Some(model("gpt-5")),
        KeepWarmPolicy::Disabled,
    )
    .await
    .unwrap();
    assert_eq!(second.override_id, first.override_id);
    assert_eq!(second.policy, KeepWarmPolicy::Disabled);

    let refused = set_for_model(
        &mut connection,
        &mut ids,
        asking.scope(KeepWarmScopeKind::Session),
        HarnessKind::Cursor,
        Some(model("gpt-5")),
        warm(30, 2),
    )
    .await;
    assert_eq!(
        refused,
        Err(KeepWarmServiceError::ModelOverrideAtSessionScope)
    );
    let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM keep_warm_model_overrides")
        .fetch_one(&mut connection)
        .await
        .unwrap();
    assert_eq!(rows, 1);
}

#[tokio::test]
async fn pages_walk_both_kinds_of_override_once_in_key_order() {
    let mut connection = store().await;
    let mut ids = Ids(0);
    let asking = subject(HarnessKind::Cursor);
    let mut expected = Vec::new();
    for kind in [KeepWarmScopeKind::Organization, KeepWarmScopeKind::Machine] {
        for for_model in [None, Some(model("gpt-5")), Some(model("composer-1"))] {
            let row = set_for_model(
                &mut connection,
                &mut ids,
                asking.scope(kind),
                HarnessKind::Cursor,
                for_model,
                KeepWarmPolicy::Disabled,
            )
            .await
            .unwrap();
            expected.push((
                scope_tag(&row.scope),
                row.model
                    .map_or_else(String::new, |key| key.as_str().to_owned()),
            ));
        }
    }
    expected.sort();
    let size = KeepWarmPageSize::try_from(4).unwrap();
    let mut seen = Vec::new();
    let mut after = None;
    loop {
        let mut tx = lent(&mut connection);
        let page = KeepWarmService::in_transaction(&mut tx)
            .list_overrides(after.as_ref(), size)
            .await
            .unwrap();
        seen.extend(page.overrides.iter().map(|row| {
            (
                scope_tag(&row.scope),
                row.model
                    .as_ref()
                    .map_or_else(String::new, |key| key.as_str().to_owned()),
            )
        }));
        match page.next {
            Some(next) => after = Some(next),
            None => break,
        }
    }
    assert_eq!(
        seen, expected,
        "every override once, harness-wide before its models"
    );
}

#[tokio::test]
async fn the_session_toggle_pauses_restores_and_never_bypasses_an_owner_disable() {
    let mut connection = store().await;
    register_subject_session(&mut connection).await;
    let mut ids = Ids(0);
    let claude = subject(HarnessKind::Claude);
    let compiled = resolve(&mut connection, &claude).await;
    assert!(
        compiled.session_toggle_enabled,
        "a session is on by default"
    );
    assert_eq!(compiled.policy, warm(55, 3));

    let off = toggle(&mut connection, false, 0).await;
    let paused = resolve(&mut connection, &claude).await;
    assert_eq!(
        (paused.policy, paused.source, paused.session_toggle_enabled),
        (
            KeepWarmPolicy::Disabled,
            KeepWarmSource::SessionToggleOff {
                inherited: KeepWarmCadence::new(55, 3).unwrap()
            },
            false
        )
    );

    let on = toggle(&mut connection, true, 60).await;
    assert_eq!((on.created_at, on.updated_at), (off.created_at, at(60)));
    assert_eq!(resolve(&mut connection, &claude).await, compiled);

    let disable = set_for_model(
        &mut connection,
        &mut ids,
        claude.scope(KeepWarmScopeKind::Workspace),
        HarnessKind::Claude,
        None,
        KeepWarmPolicy::Disabled,
    )
    .await
    .unwrap();
    let capped = resolve(&mut connection, &claude).await;
    assert_eq!(capped.policy, KeepWarmPolicy::Disabled);
    assert!(capped.session_toggle_enabled);
    assert_eq!(
        capped.source,
        KeepWarmSource::Override {
            scope: disable.scope,
            override_id: disable.override_id,
            model: None,
        }
    );
    let overrides: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM keep_warm_overrides")
        .fetch_one(&mut connection)
        .await
        .unwrap();
    assert_eq!(overrides, 1, "toggling never writes a cadence override");
}

#[tokio::test]
async fn a_toggle_for_a_session_central_never_registered_is_refused_by_the_store() {
    let mut connection = store().await;
    let mut tx = lent(&mut connection);
    let refused = KeepWarmService::in_transaction(&mut tx)
        .set_session_toggle(&subject(HarnessKind::Claude).session, false, at(0))
        .await;
    assert_eq!(
        refused,
        Err(KeepWarmServiceError::Store(StoreFailure::Unavailable))
    );
}

#[tokio::test]
async fn legacy_overrides_survive_upgrade_and_remain_writable() {
    let full = sqlx::migrate!("../fleet-storage-schema/migrations/central");
    let previous = sqlx::migrate::Migrator::with_migrations(
        full.iter().filter(|m| m.version <= 44).cloned().collect(),
    );
    let mut db = database(&previous).await;
    register_subject_session(&mut db).await;
    let time = "2027-01-01T00:00:00.000Z";
    for (id, scope, owner, harness, minutes, hours) in [
        (51, "org", 1, "antigravity", 23, 1),
        (52, "org", 1, "claude", 55, 3),
        (53, "machine", 3, "cursor", 20, 1),
        (54, "workspace", 2, "antigravity", 120, 1),
        (55, "org", 1, "codex", 0, 0),
        (56, "session", 4, "cursor", 0, 0),
    ] {
        sqlx::query("INSERT INTO keep_warm_overrides VALUES (?,?,?,?,?,?,?,?,?)")
            .bind(key(id))
            .bind(scope)
            .bind(key(owner))
            .bind(harness)
            .bind(i64::from(minutes > 0))
            .bind((minutes > 0).then_some(minutes))
            .bind((hours > 0).then_some(hours))
            .bind(time)
            .bind(time)
            .execute(&mut db)
            .await
            .unwrap();
    }
    sqlx::query(
        "INSERT INTO keep_warm_model_overrides VALUES (?,'org',?,'claude','opus',1,25,3,?,?)",
    )
    .bind(key(57))
    .bind(key(1))
    .bind(time)
    .bind(time)
    .execute(&mut db)
    .await
    .unwrap();
    sqlx::query("INSERT INTO keep_warm_session_toggles VALUES (?,0,?,?)")
        .bind(key(4))
        .bind(time)
        .bind(time)
        .execute(&mut db)
        .await
        .unwrap();
    full.run(&mut db).await.unwrap();
    let mut tx = lent(&mut db);
    let rows = KeepWarmService::in_transaction(&mut tx)
        .list_overrides(None, KeepWarmPageSize::try_from(10_u16).unwrap())
        .await
        .unwrap()
        .overrides;
    assert_eq!(rows.len(), 7);
    for (id, minutes, count) in [
        (51, 23, 2),
        (52, 55, 3),
        (53, 20, 2),
        (54, 120, 1),
        (55, 0, 0),
        (56, 0, 0),
        (57, 25, 7),
    ] {
        let row = rows
            .iter()
            .find(|row| row.override_id.as_str() == key(id))
            .unwrap();
        match row.policy {
            KeepWarmPolicy::Enabled(c) => {
                assert_eq!((c.every_minutes(), c.max_pings()), (minutes, count))
            }
            KeepWarmPolicy::Disabled => assert_eq!(count, 0),
        }
    }
    assert!(
        matches!(resolve(&mut db,&running(HarnessKind::Claude,"opus")).await.source,KeepWarmSource::SessionToggleOff{inherited} if inherited.max_pings()==7)
    );
    let updated = set(
        &mut db,
        &mut Ids(100),
        subject(HarnessKind::Antigravity).scope(KeepWarmScopeKind::Workspace),
        HarnessKind::Antigravity,
        warm(60, 2),
        10,
    )
    .await;
    assert_eq!(updated.override_id.as_str(), key(54));
    let legacy: (i64, i64, i64) = sqlx::query_as(
        "SELECT enabled,every_minutes,for_hours FROM keep_warm_overrides WHERE override_id=?",
    )
    .bind(key(54))
    .fetch_one(&mut db)
    .await
    .unwrap();
    assert_eq!(legacy, (1, 60, 3));
}
