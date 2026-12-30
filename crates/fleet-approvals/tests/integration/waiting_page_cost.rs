use super::native_approval_store::NativeApprovalStoreFixture;
use fleet_approvals::waiting_page_fixture::{
    ALL, DESTINATIONS, EXPLAIN_WAITING, ORGANIZATION, PROVENANCE, REQUESTS, WAITING, WORKSPACE,
    WORKSPACES, check_plan,
};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
use std::process::Command;

fn waiting_page_report(path: &std::path::Path, cursor: &str) -> std::io::Result<String> {
    let shell = std::env::var_os("SESSION_SQLITE_SCAN_CLI").unwrap_or_else(|| "sqlite3".into());
    let output = Command::new(shell)
        .args(["-batch", "-bail", "-readonly"])
        .arg(path)
        .args([
            ".parameter init",
            &format!(".parameter set ?1 '{ORGANIZATION}'"),
            &format!(".parameter set ?2 '{cursor}'"),
            &format!(".parameter set ?3 '{WORKSPACES}'"),
            ".parameter set ?4 null",
            ".parameter set ?5 ''",
            ".parameter set ?6 51",
            EXPLAIN_WAITING,
            ".stats vmstep",
            WAITING,
        ])
        .output()?;
    if !output.status.success() {
        return Err(std::io::Error::other(
            String::from_utf8_lossy(&output.stderr).into_owned(),
        ));
    }
    String::from_utf8(output.stdout).map_err(std::io::Error::other)
}

#[tokio::test]
async fn waiting_page_cost_is_independent_of_ended_history() {
    let fixture = NativeApprovalStoreFixture::open_fresh().await;
    let path = fixture.database_path();
    let mut db = SqliteConnection::connect_with(&SqliteConnectOptions::new().filename(&path))
        .await
        .unwrap();
    sqlx::query(WORKSPACE).execute(&mut db).await.unwrap();
    let mut first = 1_i64;
    const FIRST: &str = "019a0000-0000-7000-8200-000000000001";
    const SECOND: &str = "019a0000-0000-7000-8200-000000000002";
    const THIRD: &str = "019a0000-0000-7000-8200-000000000003";
    let mut first_page_steps = None;
    let mut cursor_page_steps = None;
    for ended in [100_i64, 1000, 5000, 10000] {
        let last = ended + 3;
        for sql in [REQUESTS, PROVENANCE, DESTINATIONS] {
            let writes = sqlx::query(sql)
                .bind(first)
                .bind(last)
                .execute(&mut db)
                .await
                .unwrap();
            assert_eq!(
                writes.rows_affected(),
                u64::try_from(last - first + 1).unwrap()
            );
        }
        first = last + 1;
        for (cursor, expected, baseline) in [
            ("", [THIRD, SECOND, FIRST].as_slice(), &mut first_page_steps),
            (THIRD, [SECOND, FIRST].as_slice(), &mut cursor_page_steps),
        ] {
            let report = waiting_page_report(&path, cursor).unwrap();
            println!("{ended} ended, cursor {cursor:?}\n{report}");
            check_plan(&report);
            let actual = report
                .lines()
                .filter(|line| line.contains("|waiting|"))
                .map(|line| {
                    line.split('|')
                        .nth(5)
                        .expect("waiting row has no request ID")
                })
                .collect::<Vec<_>>();
            assert_eq!(actual, expected);
            let (_, steps) = report
                .split_once("VM-steps:")
                .expect("SQLite did not report VM steps");
            let steps = steps.trim().parse::<u64>().unwrap();
            assert!(steps < 1000);
            let reference = *baseline.get_or_insert(steps);
            assert!(steps.abs_diff(reference) * 10 <= reference);
        }
        let rows = sqlx::query(ALL)
            .bind(ORGANIZATION)
            .bind("")
            .bind(1_i64)
            .bind("2026-11-30")
            .bind(0_i64)
            .bind(51_i64)
            .bind(WORKSPACES)
            .bind(None::<String>)
            .bind("")
            .fetch_all(&mut db)
            .await
            .unwrap();
        assert_eq!(rows.len(), 51);
        use sqlx::Row;
        assert!(
            rows.iter()
                .all(|row| row.get::<String, _>("record_state") == "ended")
        );
    }
    db.close().await.unwrap();
}

#[tokio::test]
async fn waiting_skips_expired_observation_and_all_keeps_the_ended_row() {
    use super::{
        approval_atomicity_person::{apply_person, person_attachment},
        approval_atomicity_raise_stop::waiting_approval,
        fixtures::HOUR,
    };
    use approval_request_protocol::{ApprovalListFilter, ApprovalListReply};
    use fleet_approvals::PersonApprovalStoreReply;
    use fleet_signin::approval_person_commands::{ApprovalListRequest, ApprovalPersonOperation};
    let (fixture, holder, _, request, _) = waiting_approval("Observe the waiting selection").await;
    fixture.clock.set_millis(HOUR);
    let person = person_attachment(&fixture, &holder).await;
    for (filter, waiting, all, count) in [
        (ApprovalListFilter::Waiting, 1, 0, 0),
        (ApprovalListFilter::All, 0, 2, 1),
    ] {
        let command = ApprovalPersonOperation::List(ApprovalListRequest {
            organization: holder.organization_id.clone(),
            filter,
            cursor: None,
            session_id: None,
            limit: Default::default(),
        });
        let (result, evidence) = apply_person(&fixture, None, &person, &command).await;
        let (proof, output) = result.unwrap();
        let PersonApprovalStoreReply::List(reply) = output.reply else {
            panic!("expected person list")
        };
        let ApprovalListReply::Page { items, next } = reply.take_fixture_reply(&proof).unwrap();
        assert!(next.is_none());
        assert_eq!(items.len(), count);
        if let Some(item) = items.first() {
            assert_eq!(item.request_id(), request.request_id());
        }
        assert_eq!(
            evidence
                .sql_reads
                .iter()
                .filter(|sql| **sql == WAITING)
                .count(),
            waiting
        );
        assert_eq!(
            evidence.sql_reads.iter().filter(|sql| **sql == ALL).count(),
            all
        );
    }
}
