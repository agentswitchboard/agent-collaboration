use super::*;
use workspace_ids::SessionRef;

#[test]
fn the_system_mail_insert_fits_its_owning_central_schema() -> Result<(), Box<dyn std::error::Error>>
{
    let now = "2030-01-01T00:00:00Z".parse()?;
    let message = mail::MessageRecord {
        message_id: "019f0000-0000-7000-8000-000000000031".parse()?,
        sender: mail::MessageSender::Central,
        target: SessionRef {
            machine_id: "019f0000-0000-7000-8000-000000000032".parse()?,
            session_id: "schema-witness".to_owned().try_into()?,
        },
        body: mail::MessageBody::Notice { items: vec![] },
        state: mail::MessageState::Queued,
        source: None,
        created_at: now,
        updated_at: now,
    };
    macro_rules! checked_insert {
        ($file:literal, $($arg:expr),+ $(,)?) => {
            sqlx::query_file!($file, $($arg),+)
        };
    }
    let _ = system_mail_insert!(checked_insert, &message, Option::<String>::None);
    Ok(())
}

#[test]
fn general_mail_writers_reject_even_a_well_formed_sourced_notice() {
    let now = "2030-01-01T00:00:00Z".parse().unwrap();
    let source = mail::NoticeSource {
        change_id: "019f0000-0000-7000-8000-000000000035".parse().unwrap(),
        workspace_id: "019f0000-0000-7000-8000-000000000036".parse().unwrap(),
        thread_id: Some("019f0000-0000-7000-8000-000000000037".parse().unwrap()),
        recipient_actor: "019f0000-0000-7000-8000-000000000038".parse().unwrap(),
    };
    let item = mail::NoticeItem {
        workspace_id: source.workspace_id.clone(),
        change_id: source.change_id.clone(),
        thread_id: source.thread_id.clone(),
        position: 1_u64.try_into().unwrap(),
        item: workspace_model::ItemRef::Thread(source.thread_id.clone().unwrap()),
        actor: "019f0000-0000-7000-8000-000000000039".parse().unwrap(),
        event: workspace_model::ChangeEvent::Resolved,
    };
    let target_session = source.recipient_actor.as_str().parse().unwrap();
    let message = mail::MessageRecord {
        message_id: "019f0000-0000-7000-8000-000000000031".parse().unwrap(),
        sender: mail::MessageSender::Central,
        target: SessionRef {
            machine_id: "019f0000-0000-7000-8000-000000000032".parse().unwrap(),
            session_id: "recipient".to_owned().try_into().unwrap(),
        },
        body: mail::MessageBody::Notice { items: vec![item] },
        state: mail::MessageState::Queued,
        source: Some(source),
        created_at: now,
        updated_at: now,
    };
    for refusal in [
        insert_message(&message).unwrap_err(),
        insert_message_for_session(&message, Some(&target_session)).unwrap_err(),
        plan_queued_system_message(&message).unwrap_err(),
        plan_queued_system_message_for_session(&message, Some(&target_session)).unwrap_err(),
    ] {
        assert_eq!(refusal, corrupt("mail_messages.message_kind"));
    }
}

/// Fleet-wakes admits a wake due at 2262-04-10T23:45Z at the latest. Fired on
/// time, its mail and expiry plan cleanly; a wake due at the end of a later
/// seven-day window would have no supported deadline.
#[test]
fn the_latest_admitted_wake_fires_with_a_supported_delivery_deadline() {
    let fired = |at: &str| {
        let at = at.parse().unwrap();
        mail::MessageRecord {
            message_id: "019f0000-0000-7000-8000-000000000041".parse().unwrap(),
            sender: mail::MessageSender::Central,
            target: SessionRef {
                machine_id: "019f0000-0000-7000-8000-000000000042".parse().unwrap(),
                session_id: "latest-wake".to_owned().try_into().unwrap(),
            },
            body: mail::MessageBody::Wake {
                wake_id: "019f0000-0000-7000-8000-000000000043".parse().unwrap(),
                text: "wake".to_owned().try_into().unwrap(),
                delivery: None,
                generation_guard: None,
            },
            state: mail::MessageState::Queued,
            source: None,
            created_at: at,
            updated_at: at,
        }
    };
    let latest = fired("2262-04-10T23:45:00Z");
    assert_eq!(
        crate::message_deadline::system_message_deadline(latest.created_at),
        Some("2262-04-11T23:45:00Z".parse().unwrap())
    );
    assert!(plan_queued_system_message(&latest).is_ok());
    for refused in ["2262-04-10T23:50:00Z", "2262-04-11T11:45:00Z"] {
        assert!(
            plan_queued_system_message(&fired(refused)).is_err(),
            "{refused} has no supported deadline"
        );
    }
}
