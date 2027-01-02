//! Production and the offline SQLx witness share every statement. SQLite checks parameter arity.
macro_rules! lease_query {
    ($name:ident, $path:literal, [$($arg:expr),*]) => {
        pub(super) const $name: &str = include_str!(concat!("../../", $path));
        #[cfg(test)]
        const _: () = {
            fn check_schema() {
                let _ = sqlx::query_file!($path, $($arg),*);
            }
            let _ = check_schema;
        };
    };
}

lease_query!(
    ELIGIBLE_SESSION,
    "src/queries/approval_lease_eligible_session.sql",
    [0_i64, 0_i64]
);
lease_query!(
    LIVE_TARGETS,
    "src/queries/approval_lease_live_targets.sql",
    [0_i64, 0_i64, 0_i64, 0_i64]
);
lease_query!(
    INSERT_GRANT,
    "src/queries/approval_lease_insert_grant.sql",
    [
        0_i64, 0_i64, 0_i64, 0_i64, 0_i64, 0_i64, 0_i64, 0_i64, 0_i64, 0_i64, 0_i64, 0_i64, 0_i64,
        0_i64, 0_i64, 0_i64
    ]
);
lease_query!(
    OVERDUE_GRANTS,
    "src/queries/approval_lease_overdue_grants.sql",
    [0_i64, 0_i64]
);
lease_query!(
    LIST_PAGE,
    "src/queries/approval_lease_list_page.sql",
    [0_i64, 0_i64, 0_i64, 0_i64, 0_i64, 0_i64, 0_i64]
);
lease_query!(
    STAGE_ACTIVATION,
    "src/queries/approval_lease_stage_activation.sql",
    [0_i64, 0_i64, 0_i64]
);
lease_query!(
    RETRY_ACTIVATION,
    "src/queries/approval_lease_retry_activation.sql",
    [0_i64, 0_i64, 0_i64, 0_i64, 0_i64, 0_i64]
);
lease_query!(
    PENDING_ACTIVATION,
    "src/queries/approval_lease_pending_activation.sql",
    [0_i64, 0_i64]
);
lease_query!(
    SESSION_GRANTS,
    "src/queries/approval_lease_session_grants.sql",
    [0_i64, 0_i64]
);
lease_query!(
    RUN_GRANTS,
    "src/queries/approval_lease_run_grants.sql",
    [0_i64, 0_i64]
);
lease_query!(
    RETIRE_ACTIVATIONS,
    "src/queries/approval_lease_retire_activations.sql",
    [0_i64, 0_i64, 0_i64, 0_i64]
);
lease_query!(
    ACTIVATION_STATE,
    "src/queries/approval_lease_activation_state.sql",
    [0_i64, 0_i64, 0_i64, 0_i64, 0_i64]
);
lease_query!(
    RECOVER_GRANTS,
    "src/queries/approval_lease_recover_grants.sql",
    [0_i64, 0_i64, 0_i64, 0_i64]
);
lease_query!(
    ARM_ACTIVATION,
    "src/queries/approval_lease_arm_activation.sql",
    [0_i64, 0_i64, 0_i64, 0_i64]
);
lease_query!(
    ACTIVATE_GRANT,
    "src/queries/approval_lease_activate_grant.sql",
    [0_i64, 0_i64, 0_i64]
);
lease_query!(
    READ_GRANT,
    "src/queries/approval_lease_read_grant.sql",
    [0_i64, 0_i64]
);
lease_query!(
    END_GRANT,
    "src/queries/approval_lease_end_grant.sql",
    [0_i64, 0_i64, 0_i64, 0_i64, 0_i64, 0_i64]
);
lease_query!(
    LIVE_ACTIVATIONS,
    "src/queries/approval_lease_live_activations.sql",
    [0_i64]
);
lease_query!(
    END_ACTIVATIONS,
    "src/queries/approval_lease_end_activations.sql",
    [0_i64, 0_i64, 0_i64, 0_i64]
);
lease_query!(
    ERASE_ACTIVATION_BATCH,
    "src/queries/approval_lease_erase_activation_batch.sql",
    [0_i64]
);
lease_query!(
    REMAINING_ACTIVATION,
    "src/queries/approval_lease_remaining_activation.sql",
    [0_i64]
);
lease_query!(
    ERASE_GRANT,
    "src/queries/approval_lease_erase_grant.sql",
    [0_i64, 0_i64]
);
lease_query!(
    MATCHING_GRANTS,
    "src/queries/approval_lease_matching_grants.sql",
    [0_i64, 0_i64, 0_i64, 0_i64, 0_i64, 0_i64, 0_i64]
);
