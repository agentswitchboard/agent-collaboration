use super::{
    CHILD, Counts, FOURTH, MACHINE, Number, OLDER, PARENT, REGISTERED, Sessions, Statement, THIRD,
    Text, WORKSPACE, Workload, seeded_store,
};

#[tokio::test]
async fn hidden_sessions_never_consume_a_page_slot_after_upgrade() {
    let mut baseline = None;
    for size in [100, 5000] {
        let mut work = Workload {
            db: seeded_store(size, MACHINE).await,
            counts: Counts::new(),
        };
        // Place a long hidden prefix and one hidden row between visible cursor positions.
        sqlx::query("UPDATE actor_machine_sessions SET is_ephemeral=1, registered_at=CASE WHEN central_session_id=? THEN registered_at ELSE '2026-12-26T12:00:00.000Z' END WHERE central_session_id=? OR central_session_id<?")
            .bind(CHILD).bind(CHILD).bind(PARENT).execute(&mut work.db).await.unwrap();
        for (first, after, mut arguments) in [
            (
                statement!(
                    "list_workspace_first",
                    "actor_machine_sessions_by_workspace_registered"
                ),
                statement!(
                    "list_workspace_after",
                    "actor_machine_sessions_by_workspace_registered"
                ),
                vec![Text(WORKSPACE)],
            ),
            (
                statement!(
                    "list_workspace_machine_first",
                    "actor_machine_sessions_by_workspace_machine_registered"
                ),
                statement!(
                    "list_workspace_machine_after",
                    "actor_machine_sessions_by_workspace_machine_registered"
                ),
                vec![Text(WORKSPACE), Text(MACHINE)],
            ),
            (
                statement!(
                    "list_machine_sessions_first",
                    "actor_machine_sessions_by_machine_registered"
                ),
                statement!(
                    "list_machine_sessions_after",
                    "actor_machine_sessions_by_machine_registered"
                ),
                vec![Text(MACHINE)],
            ),
            (
                statement!(
                    "list_org_sessions_first",
                    "actor_machine_sessions_by_registered"
                ),
                statement!(
                    "list_org_sessions_after",
                    "actor_machine_sessions_by_registered"
                ),
                vec![],
            ),
        ] {
            arguments.extend([Text(OLDER), Number(2)]);
            work.measure(
                first,
                "hidden prefix",
                &arguments,
                Sessions(&[FOURTH, THIRD]),
            )
            .await;
            arguments.pop();
            arguments.extend([Text(REGISTERED), Text(THIRD), Number(2)]);
            work.measure(after, "hidden child", &arguments, Sessions(&[PARENT]))
                .await;
        }
        sqlx::query("UPDATE actor_machine_sessions SET is_ephemeral=0 WHERE central_session_id=?")
            .bind(CHILD)
            .execute(&mut work.db)
            .await
            .unwrap();
        work.measure(
            statement!(
                "list_workspace_after",
                "actor_machine_sessions_by_workspace_registered"
            ),
            "kept",
            &[
                Text(WORKSPACE),
                Text(OLDER),
                Text(REGISTERED),
                Text(THIRD),
                Number(2),
            ],
            Sessions(&[CHILD, PARENT]),
        )
        .await;
        if let Some(before) = baseline.replace(work.counts.clone()) {
            for (name, steps) in before {
                let after = work.counts[&name];
                eprintln!("{name} steps[100]={steps} steps[5000]={after}");
                assert!(after < 2 * steps);
            }
        }
    }
}
