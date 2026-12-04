pub(super) fn assert_switchboard_bot_queries_match_central_schema() {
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
        opt_text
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
        "src/switchboard_bot_sql/insert_bot_approval_provenance.sql",
        approval_id,
        ws_id,
        "switchboard_bot",
        ts,
        ts
    );
    let _ = sqlx::query_file!(
        "src/switchboard_bot_sql/insert_bot_approval_request.sql",
        approval_id,
        bot_id,
        opt_text,
        "Approve deploy",
        "waiting"
    );
    let _ = sqlx::query_file!(
        "src/switchboard_bot_sql/list_bot_approval_requests.sql",
        opt_text,
        opt_text,
        opt_text,
        limit
    );
}
