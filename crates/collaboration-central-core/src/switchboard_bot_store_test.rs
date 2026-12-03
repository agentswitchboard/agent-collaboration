//! Compile-time SQLx verification of every Switchboard bot query against Central migration `0024`
//! plus strict corrupt-row decode rejection tests.
use super::{
    decode_bot_approval_view, decode_bot_internal_session_view, decode_switchboard_bot_view,
};
use central_storage::{ReadOutcome, SqlValue, StoreFailure};

#[test]
fn every_switchboard_bot_query_matches_central_schema() {
    let bot_id = "019f0000-0000-7000-8000-000000000101";
    let ws_id = "019f0000-0000-7000-8000-000000000001";
    let session_id = "019f0000-0000-7000-8000-000000000201";
    let approval_id = "019f0000-0000-7000-8000-000000000301";
    let person_id = "019f0000-0000-7000-8000-000000000501";
    let opt_text: Option<&str> = None;
    let ts = "2026-12-03T10:00:00.000Z";
    let limit: i64 = 51;

    let _ = sqlx::query_file!(
        "src/switchboard_bot_sql/insert_actor_identity_bot.sql",
        bot_id,
        ts,
        ts
    );
    let _ = sqlx::query_file!(
        "src/switchboard_bot_sql/insert_switchboard_bot.sql",
        bot_id,
        ws_id,
        "Deploy Bot",
        "pi_durable",
        "active",
        person_id,
        opt_text,
        opt_text,
        ts,
        ts
    );
    let _ = sqlx::query_file!(
        "src/switchboard_bot_sql/select_switchboard_bot_by_id.sql",
        bot_id
    );
    let _ = sqlx::query_file!(
        "src/switchboard_bot_sql/update_switchboard_bot_revoke.sql",
        "revoked",
        person_id,
        ts,
        ts,
        bot_id,
        "active"
    );
    let _ = sqlx::query_file!(
        "src/switchboard_bot_sql/list_switchboard_bots.sql",
        opt_text,
        opt_text,
        opt_text,
        limit
    );
    let _ = sqlx::query_file!(
        "src/switchboard_bot_sql/insert_bot_internal_session.sql",
        session_id,
        bot_id,
        ws_id,
        "active",
        ts,
        opt_text,
        ts,
        ts
    );
    let _ = sqlx::query_file!(
        "src/switchboard_bot_sql/select_bot_internal_session_by_id.sql",
        session_id
    );
    let _ = sqlx::query_file!(
        "src/switchboard_bot_sql/update_bot_internal_session_end.sql",
        "ended",
        ts,
        ts,
        session_id,
        bot_id,
        "active"
    );
    let _ = sqlx::query_file!(
        "src/switchboard_bot_sql/list_bot_internal_sessions.sql",
        bot_id,
        opt_text,
        limit
    );
    let _ = sqlx::query_file!(
        "src/switchboard_bot_sql/insert_bot_approval_request.sql",
        approval_id,
        bot_id,
        opt_text,
        "switchboard_bot",
        ws_id,
        opt_text,
        "Approve deploy",
        "waiting",
        ts,
        ts
    );
    let _ = sqlx::query_file!(
        "src/switchboard_bot_sql/list_bot_approval_requests.sql",
        opt_text,
        opt_text,
        opt_text,
        limit
    );
}

#[test]
fn stored_row_decoders_reject_corrupt_actor_kind_enums_and_non_null_machine_id() {
    let bot_cols: Vec<String> = [
        "bot_id",
        "actor_kind",
        "workspace_id",
        "display_name",
        "harness_kind",
        "bot_state",
        "registered_by_person_id",
        "revoked_by_person_id",
        "revoked_at",
        "created_at",
        "updated_at",
    ]
    .into_iter()
    .map(String::from)
    .collect();

    let make_bot_row = |actor_kind: &str, harness: &str, state: &str| {
        vec![
            SqlValue::Text("019f0000-0000-7000-8000-000000000101".into()),
            SqlValue::Text(actor_kind.into()),
            SqlValue::Text("019f0000-0000-7000-8000-000000000001".into()),
            SqlValue::Text("Bot".into()),
            SqlValue::Text(harness.into()),
            SqlValue::Text(state.into()),
            SqlValue::Text("019f0000-0000-7000-8000-000000000501".into()),
            SqlValue::Null,
            SqlValue::Null,
            SqlValue::Text("2026-12-03T10:00:00.000Z".into()),
            SqlValue::Text("2026-12-03T10:00:00.000Z".into()),
        ]
    };

    for (actor_kind, harness, state) in [
        ("machine_session", "pi_durable", "active"),
        ("switchboard_bot", "external_webhook", "active"),
        ("switchboard_bot", "pi_durable", "paused"),
        ("switchboard_bot", "pi_durable", "revoked"),
    ] {
        let row = make_bot_row(actor_kind, harness, state);
        let outcome = ReadOutcome {
            columns: bot_cols.clone(),
            rows: vec![row.clone()],
        };
        assert!(matches!(
            decode_switchboard_bot_view(&outcome, &row),
            Err(StoreFailure::Corrupt { .. })
        ));
    }

    let sess_cols: Vec<String> = [
        "bot_session_id",
        "bot_id",
        "workspace_id",
        "session_state",
        "started_at",
        "ended_at",
        "created_at",
        "updated_at",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    let bad_sess_row = vec![
        SqlValue::Text("019f0000-0000-7000-8000-000000000201".into()),
        SqlValue::Text("019f0000-0000-7000-8000-000000000101".into()),
        SqlValue::Text("019f0000-0000-7000-8000-000000000001".into()),
        SqlValue::Text("zombie".into()),
        SqlValue::Text("2026-12-03T10:00:00.000Z".into()),
        SqlValue::Null,
        SqlValue::Text("2026-12-03T10:00:00.000Z".into()),
        SqlValue::Text("2026-12-03T10:00:00.000Z".into()),
    ];
    let sess_outcome = ReadOutcome {
        columns: sess_cols,
        rows: vec![bad_sess_row.clone()],
    };
    assert!(matches!(
        decode_bot_internal_session_view(&sess_outcome, &bad_sess_row),
        Err(StoreFailure::Corrupt { .. })
    ));

    let appr_cols: Vec<String> = [
        "approval_request_id",
        "bot_id",
        "bot_session_id",
        "origin_kind",
        "workspace_id",
        "machine_id",
        "summary",
        "state",
        "created_at",
        "updated_at",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    for (origin_kind, machine_id, state) in [
        ("machine_session", SqlValue::Null, "waiting"),
        (
            "switchboard_bot",
            SqlValue::Text("019f0000-0000-7000-8000-000000000601".into()),
            "waiting",
        ),
        ("switchboard_bot", SqlValue::Null, "bogus"),
    ] {
        let row = vec![
            SqlValue::Text("019f0000-0000-7000-8000-000000000301".into()),
            SqlValue::Text("019f0000-0000-7000-8000-000000000101".into()),
            SqlValue::Null,
            SqlValue::Text(origin_kind.into()),
            SqlValue::Text("019f0000-0000-7000-8000-000000000001".into()),
            machine_id,
            SqlValue::Text("Summary".into()),
            SqlValue::Text(state.into()),
            SqlValue::Text("2026-12-03T10:00:00.000Z".into()),
            SqlValue::Text("2026-12-03T10:00:00.000Z".into()),
        ];
        let outcome = ReadOutcome {
            columns: appr_cols.clone(),
            rows: vec![row.clone()],
        };
        assert!(matches!(
            decode_bot_approval_view(&outcome, &row),
            Err(StoreFailure::Corrupt { .. })
        ));
    }
}
