use super::*;
use workspace_ids::SessionRef;
use workspace_model::central_mail::{MessageBody, MessageRecord, MessageSender, MessageState};

#[test]
fn the_executed_transition_files_fit_the_owning_central_schema()
-> Result<(), Box<dyn std::error::Error>> {
    let id: MessageId = "019f0000-0000-7000-8000-000000000011".parse()?;
    let target: MachineId = "019f0000-0000-7000-8000-000000000012".parse()?;
    let request: workspace_model::RequestId = "019f0000-0000-7000-8000-000000000013".parse()?;
    let now: Timestamp = "2030-01-01T00:00:00Z".parse()?;
    let message = MessageRecord {
        message_id: id.clone(),
        sender: MessageSender::Central,
        target: SessionRef {
            machine_id: target.clone(),
            session_id: "fixture".to_owned().try_into()?,
        },
        body: MessageBody::Direct {
            body: "hello".to_owned().try_into()?,
            delivery: Default::default(),
            reply_to: None,
        },
        state: MessageState::Queued,
        source: None,
        created_at: now,
        updated_at: now,
    };
    let prior = DirectReducerState {
        subject: DirectMessageSubject {
            id: id.clone(),
            sender_session: None,
            sender_request_id: request,
            recipient: target,
            cutoff: now,
            still_waiting_mark: None,
            deadline_mark: now,
        },
        lifecycle: DirectLifecycle::Queued,
        still_waiting_notified_at: None,
        deadline_settled_at: None,
    };
    let encoding = DirectStateUpdate::new(&prior)?;
    macro_rules! write {
        ($file:literal, $($arg:expr),+) => { sqlx::query_file!($file, $($arg),+) };
    }
    let target_session: Option<String> = None;
    let _ = insert_outcome!(write, message, now, target_session);
    let _ = clear_attempt!(write, id);
    let _ = lifecycle_update!(write, encoding, prior, now);
    Ok(())
}
