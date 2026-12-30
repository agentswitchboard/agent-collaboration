use super::*;
pub(super) fn seed_local_board_notice(
    message_id: &str,
    machine_id: workspace_ids::MachineId,
    session_name: &str,
    workspace_id: workspace_ids::WorkspaceId,
    at: Timestamp,
) -> MessageRecord {
    let mut record = MessageRecord::queued_central(
        message_id.parse::<MessageId>().unwrap(),
        SessionRef {
            machine_id,
            session_id: session(session_name),
        },
        MessageBody::Notice {
            items: vec![NoticeItem {
                workspace_id,
                thread_id: None,
                change_id: "019f0000-0000-7000-8001-000000004f11".parse().unwrap(),
                position: ChangePosition::try_from(1).unwrap(),
                item: ModelItemRef::Post("019f0000-0000-7000-8002-000000004f11".parse().unwrap()),
                actor: "019f0000-0000-7000-8000-000000004f12".parse().unwrap(),
                event: ChangeEvent::Posted,
            }],
        },
        at,
    );
    record.updated_at = at;
    record
}

pub(super) async fn corrupt_mac_inbox_row(database: &Path, message_id: &str) {
    let sql = format!(
        "UPDATE inbox_messages SET delivery_state_json = '{{' WHERE message_id = '{message_id}';"
    );
    let output = Command::new("sqlite3")
        .arg("-batch")
        .arg("-cmd")
        .arg(".timeout 5000")
        .arg(database)
        .arg(&sql)
        .output()
        .await
        .unwrap();
    assert!(
        output.status.success(),
        "fixture SQLite failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

pub(super) async fn notice_mark_report(
    stack: &JoinedBoardStack,
    due: Timestamp,
    mark: Timestamp,
    probed: &Mutex<Vec<(Timestamp, String)>>,
    events: &[CustodyTaskEvent],
) -> String {
    let central = stack.central_fixture();
    let runtime = central
        .host
        .central(&central.organization_id)
        .await
        .unwrap();
    let engine = runtime.runtime();
    let notices = central_notices(stack).await;
    let windows = stack
        .read_central("SELECT window_id, recipient_actor, due_at FROM mail_notification_windows")
        .await;
    let attempts = stack.read_central(FAILED_NOTICE_ATTEMPTS).await;
    let scan = stack
        .mac_inbox()
        .await
        .scan_board_notice_handoffs()
        .await
        .unwrap();
    let waiting: Vec<_> = scan
        .healthy
        .iter()
        .filter(|row| row.handoff == BoardNoticeHandoff::Waiting)
        .map(|row| (row.target.session_id.as_str(), row.message_id.as_str()))
        .collect();
    let sessions: Vec<_> = probed
        .lock()
        .unwrap()
        .iter()
        .filter(|(at, _)| *at == mark)
        .map(|(_, session)| session.clone())
        .collect();
    let batch_starts: Vec<_> = engine
        .due_batch_starts()
        .into_iter()
        .filter(|start| *start >= due.timestamp_millis())
        .collect();
    let units: Vec<_> = engine
        .due_unit_starts()
        .into_iter()
        .filter(|unit| unit.batch_start_unix_millis == mark.timestamp_millis())
        .map(|unit| (unit.machine_kind, unit.subject_key))
        .collect();
    format!(
        "{mark} Central notices={notices:?} windows(id,recipient,due)={windows:?} \
         attempts(id,state,failure)={attempts:?} batch_starts_since_due_ms={batch_starts:?} \
         units={units:?} \
         window_invocations={} alarm={:?} failures={:?} Mac probed={sessions:?} \
         waiting(session,message)={waiting:?} events={events:?}",
        engine.legacy_unit_invocations().windows,
        engine.statement_host().published_alarm(),
        engine.alarm_failures(),
    )
}
