//! Meter the complete person-list walk, including all seeks and refills.
use super::{
    CountedStore, EARLY, PersonSessionQuery, SqliteCentral, database, key, read_person_sessions,
    seed_machine_sessions,
};
use central_link_protocol::person_link_rpc::PersonSessionCursor;
use std::sync::atomic::AtomicUsize;

async fn inventory(unrelated: u32, damaged: &[u32]) -> CountedStore {
    let mut db = database(&fleet_storage_schema::workspace_migrations::central_migrator()).await;
    seed_machine_sessions(&mut db).await;
    for ws in [22, 23] {
        sqlx::query("INSERT INTO directory_workspaces(workspace_id,name,state,created_at,updated_at) VALUES(?,?,'active',?,?)")
            .bind(key(ws)).bind(key(ws)).bind(EARLY).bind(EARLY).execute(&mut db).await.unwrap();
        sqlx::query("INSERT INTO login_machine_allowances(allowance_id,machine_id,workspace_id,state,change_request_id,change_origin,created_at,updated_at,allowance_generation)
            VALUES (?1,?2,?3,'active',?4,'person',?5,?5,1)")
            .bind(key(100+ws)).bind(key(6)).bind(key(ws)).bind(key(200+ws)).bind(EARLY).execute(&mut db).await.unwrap();
    }
    sqlx::query("INSERT INTO workspace_members(membership_id,workspace_id,person_id,role,state,membership_generation,added_via,added_by_person_id,created_at,updated_at)
        VALUES (?1,?2,?3,'workspace_manager','active',1,'creator',?3,?4,?4)")
        .bind(key(24)).bind(key(22)).bind(key(3)).bind(EARLY).execute(&mut db).await.unwrap();
    // Tied keys alternate between two readable workspaces. A third has
    // unrelated rows both above and below the second-page cursor.
    for (base, count, ws) in [
        (10000, 320, None),
        (100, unrelated / 2, Some(23)),
        (20000, unrelated / 2, Some(23)),
        (30000, unrelated, None),
    ] {
        sqlx::query(
            "WITH RECURSIVE seq(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM seq WHERE n<?1)
            INSERT INTO actor_identities(actor_id,actor_kind,created_at,updated_at)
            SELECT printf('01890f2e-7b4c-7cc0-98c4-%012d',n+?2),'session',?3,?3 FROM seq",
        )
        .bind(i64::from(count))
        .bind(base)
        .bind(EARLY)
        .execute(&mut db)
        .await
        .unwrap();
        sqlx::query("INSERT INTO actor_machine_sessions(central_session_id,launch_machine_id,launch_enrollment_id,launch_agent_session_id,current_machine_id,current_enrollment_id,current_agent_session_id,attachment_generation,workspace_id,agent_program,session_kind,creator_kind,secret_hash,secret_binding_state,session_state,registered_at,created_at,updated_at,title)
            SELECT actor_id,?1,?2,actor_id,?1,?2,actor_id,1,COALESCE(?3,CASE WHEN CAST(substr(actor_id,-1) AS INTEGER)%2=0 THEN ?4 ELSE ?5 END),'codex','ordinary','operator','hash','confirmed','active',?6,?6,?6,'cost'
            FROM actor_identities WHERE actor_id>?7 AND actor_id<=?8")
            .bind(key(6)).bind(key(66)).bind(ws.map(key)).bind(key(20)).bind(key(22)).bind(EARLY)
            .bind(key(base)).bind(key(base+count)).execute(&mut db).await.unwrap();
    }
    // An equally large hidden prefix belongs to readable workspaces on this Mac.
    // It must affect neither the visible cursor nor the number of page reads.
    sqlx::query("UPDATE actor_machine_sessions SET is_ephemeral=1 WHERE central_session_id>? AND central_session_id<=?")
        .bind(key(30000)).bind(key(30000+unrelated)).execute(&mut db).await.unwrap();
    for &bad in damaged {
        sqlx::query(
            "UPDATE actor_machine_sessions SET agent_program='invalid' WHERE central_session_id=?",
        )
        .bind(key(bad))
        .execute(&mut db)
        .await
        .unwrap();
    }
    CountedStore {
        sqlite: SqliteCentral::from_connection(db),
        reads: AtomicUsize::new(0),
        budget: 64,
        statements: Default::default(),
    }
}

async fn measure(unrelated: u32) -> Vec<usize> {
    let store = inventory(unrelated, &[]).await;
    let person = key(3).parse().unwrap();
    let machine = key(6).parse().unwrap();
    let mut costs = Vec::new();
    for multi in [false, true] {
        let mut readable = [key(20).parse().unwrap()]
            .into_iter()
            .collect::<std::collections::BTreeSet<_>>();
        if multi {
            readable.insert(key(22).parse().unwrap());
        }
        for pinned in [false, true] {
            let mut after = None;
            for page in 0..2 {
                let (steps, result) = store
                    .sqlite
                    .vm_steps(read_person_sessions(
                        &store,
                        PersonSessionQuery {
                            readable_workspaces: &readable,
                            person: &person,
                            target_machine_id: pinned.then_some(&machine),
                            title_contains: None,
                            after: after.as_ref(),
                            read_limit: 51,
                        },
                    ))
                    .await;
                let (rows, skipped) = result.unwrap();
                assert_eq!(skipped.count(), 0);
                assert_eq!(rows.len(), 51);
                for (i, row) in rows.iter().enumerate() {
                    let n =
                        10320 - (page * 50 + u32::try_from(i).unwrap()) * if multi { 1 } else { 2 };
                    assert_eq!(row.central_session_id.as_str(), key(n));
                }
                let last = &rows[49];
                after = Some(PersonSessionCursor {
                    registered_at: last.registered_at.clone(),
                    central_session_id: last.central_session_id.clone(),
                });
                let statements = std::mem::take(&mut *store.statements.lock().unwrap());
                assert_eq!(statements.len(), readable.len());
                for statement in statements {
                    let plan = store.sqlite.query_plan(statement).await;
                    println!(
                        "SQLITE-COST-01 read_person_sessions unrelated={unrelated} multi={multi} pinned={pinned} page={page} steps={steps} plan={plan:?}"
                    );
                    let index = if pinned {
                        "actor_machine_sessions_by_workspace_machine_registered"
                    } else {
                        "actor_machine_sessions_by_workspace_registered"
                    };
                    assert!(plan.iter().any(|s| {
                        s.contains(&format!("SEARCH s USING INDEX {index} "))
                            && s.contains("workspace_id=?")
                            && s.contains("is_ephemeral=?")
                            && (!pinned || s.contains("current_machine_id=?"))
                            && (page == 0 || s.contains("registered_at") && s.contains('<'))
                    }));
                    assert!(
                        !plan
                            .iter()
                            .any(|s| s.contains("SCAN ") || s.contains("TEMP B-TREE"))
                    );
                }
                assert!(steps > 0);
                costs.push(steps);
            }
        }
    }
    costs
}

#[tokio::test]
async fn person_session_reads_seek_each_workspace_at_constant_cost() {
    let small = measure(100).await;
    let large = measure(5000).await;
    assert_eq!(small, large);
    assert!(large.iter().zip(small).all(|(big, base)| *big < 2 * base));
}

#[tokio::test]
async fn merged_pages_refill_only_exhausted_streams_and_skip_damage_in_global_order() {
    let store = inventory(100, &[10320, 10319, 10318, 10316, 10314]).await;
    let (rows, skips) = read_person_sessions(
        &store,
        PersonSessionQuery {
            readable_workspaces: &[key(20).parse().unwrap(), key(22).parse().unwrap()]
                .into_iter()
                .collect(),
            person: &key(3).parse().unwrap(),
            target_machine_id: None,
            title_contains: None,
            after: None,
            read_limit: 2,
        },
    )
    .await
    .unwrap();
    assert_eq!(
        rows.iter()
            .map(|s| s.central_session_id.as_str())
            .collect::<Vec<_>>(),
        [key(10317), key(10315)]
    );
    assert_eq!(skips.ids(), [10320, 10319, 10318, 10316].map(key));
    assert_eq!(skips.count(), 4);
}
