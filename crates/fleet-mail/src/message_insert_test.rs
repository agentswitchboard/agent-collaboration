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
