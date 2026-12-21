use super::fresh_admin_second_factor;
use fleet_identity_protocol::UnixSeconds;

#[test]
fn only_factor_times_inside_the_applying_window_are_fresh() {
    let at = 1_900_000_000;
    let time_ms = at * 1000;
    for now_ms in [time_ms, time_ms + 1_200_000, time_ms + 3_600_000] {
        assert_eq!(
            fresh_admin_second_factor(Some(at), now_ms),
            Some(UnixSeconds::try_from(at).unwrap()),
        );
    }

    for (factor, now_ms) in [
        (None, time_ms),
        (Some(at), time_ms - 1),
        (Some(at), time_ms + 3_600_001),
        (Some(i64::MAX), time_ms),
    ] {
        assert_eq!(fresh_admin_second_factor(factor, now_ms), None);
    }
}

#[tokio::test]
async fn reserve_proof_accepts_twenty_minutes_and_one_hour_but_not_one_millisecond_more() {
    use crate::person_proof_store::{ProofReservation, reserve_proof};
    use central_storage::SqlValue;
    use sqlx::{Connection, SqliteConnection};

    let mut db = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    fleet_storage_schema::workspace_migrations::central_migrator()
        .run(&mut db)
        .await
        .unwrap();
    let organization = "019f0000-0000-7000-8000-00000000d001";
    sqlx::query("INSERT INTO signin_authorization_floors
        (id,minimum_revision,state,permission_policy_digest,request_reject_through_ms,created_at,updated_at)
        VALUES (?,1,'active',?,0,0,0)")
        .bind(organization).bind("a".repeat(128)).execute(&mut db).await.unwrap();

    let factor = 1_900_000_000_i64;
    for (age_ms, expected) in [(1_200_000, 1), (3_600_000, 1), (3_600_001, 0)] {
        let now_ms = factor * 1000 + age_ms;
        let reservation = ProofReservation {
            proof_id: format!("019f0000-0000-7000-8000-{age_ms:012x}"),
            organization,
            request_time_ms: now_ms,
            operation: None,
            person: "019f0000-0000-7000-8000-00000000d002",
            session: "019f0000-0000-7000-8000-00000000d003",
            intent_digest: "digest",
            proof_key_thumbprint: "thumbprint",
            effective_expiry_ms: now_ms + 60_000,
            proof_time_ms: now_ms,
            second_factor_at: Some(factor),
            require_fresh_factor: true,
        };
        let statement = reserve_proof(reservation, now_ms).unwrap().statement;
        let mut query = sqlx::query(statement.sql);
        for arg in statement.args {
            query = match arg {
                SqlValue::Integer(value) => query.bind(value.get()),
                SqlValue::Text(value) => query.bind(value),
                SqlValue::Null => query.bind(None::<String>),
                SqlValue::Blob(value) => query.bind(value),
            };
        }
        let written = query.execute(&mut db).await.unwrap().rows_affected();
        assert_eq!(written, expected, "factor age {age_ms} ms");
    }
}
