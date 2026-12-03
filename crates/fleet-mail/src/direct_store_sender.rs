//! Resolve present sender facts on the owning executor.
use crate::DirectReadFailure;
use central_storage::StoreFailure;
use fleet_lent_transaction::CentralTransaction;
use fleet_runtime_ports::workspace_decode_error::corrupt;
use sqlx::{ColumnIndex, Database, Decode, Encode, IntoArguments, Type};
use workspace_model::{
    ActorIdentityId, Identity, ResolvedSender,
    central_mail::{MessageBody, MessageRecord, MessageSender},
};

#[derive(sqlx::FromRow)]
struct StoredSender {
    actor_kind: String,
    #[sqlx(rename = "machine_id!")]
    machine_id: String,
    #[sqlx(rename = "agent_session_id!")]
    agent_session_id: String,
    #[sqlx(rename = "person_id!")]
    person_id: String,
}

#[derive(sqlx::FromRow)]
struct StoredLabel {
    label: String,
}

macro_rules! actor_query {
    ($emit:ident, $actor:expr) => {
        $emit!(
            "src/queries/read_message_sender_session.sql",
            $actor.to_string()
        )
    };
}
macro_rules! label_query {
    ($emit:ident, $machine:expr) => {
        $emit!(
            "src/queries/read_offer_machine_label.sql",
            $machine.to_string()
        )
    };
}
macro_rules! bind_sender_lookup {
    ($file:literal, $argument:expr) => {
        sqlx::query_as::<T::Database, _>(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/",
            $file
        )))
        .bind($argument)
    };
}

pub(crate) async fn read_sender_identity<T: CentralTransaction>(
    tx: &mut T,
    actor: &ActorIdentityId,
) -> Result<Option<Identity>, StoreFailure>
where
    <T::Database as Database>::Arguments: IntoArguments<T::Database>,
    String: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    for<'r> &'r str: ColumnIndex<<T::Database as Database>::Row>,
{
    let row: Option<StoredSender> = actor_query!(bind_sender_lookup, actor)
        .fetch_optional(tx.executor())
        .await
        .map_err(|_| StoreFailure::Unavailable)?;
    row.map(|row| match row.actor_kind.as_str() {
        "session" if row.person_id.is_empty() => Ok(Identity::AgentSession {
            session: workspace_ids::SessionRef {
                machine_id: row
                    .machine_id
                    .parse()
                    .map_err(|_| corrupt("actor_machine_sessions.machine_id"))?,
                session_id: row
                    .agent_session_id
                    .parse()
                    .map_err(|_| corrupt("actor_machine_sessions.agent_session_id"))?,
            },
        }),
        "person" if row.machine_id.is_empty() && row.agent_session_id.is_empty() => {
            Ok(Identity::Person {
                person_id: row
                    .person_id
                    .parse()
                    .map_err(|_| corrupt("actor_persons.person_id"))?,
            })
        }
        _ => Err(corrupt("actor_identities.actor_kind")),
    })
    .transpose()
}

pub(crate) async fn resolve_offer_sender<T: CentralTransaction>(
    tx: &mut T,
    message: &MessageRecord,
) -> Result<ResolvedSender, DirectReadFailure>
where
    <T::Database as Database>::Arguments: IntoArguments<T::Database>,
    String: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    for<'r> &'r str: ColumnIndex<<T::Database as Database>::Row>,
{
    let identity = match &message.sender {
        MessageSender::Central => None,
        MessageSender::Actor(actor) => read_sender_identity(tx, actor)
            .await
            .map_err(DirectReadFailure::from_store)?,
    };
    match identity {
        Some(Identity::AgentSession { session }) => {
            let row: Option<StoredLabel> = label_query!(bind_sender_lookup, session.machine_id)
                .fetch_optional(tx.executor())
                .await
                .map_err(|_| DirectReadFailure::Unavailable)?;
            let machine_label = row
                .map(|row| {
                    row.label
                        .try_into()
                        .map_err(|_| DirectReadFailure::from_store(corrupt("login_machines.label")))
                })
                .transpose()?;
            Ok(ResolvedSender::Session {
                session,
                display_name: None,
                machine_label,
            })
        }
        Some(Identity::Person { person_id }) => Ok(ResolvedSender::Person {
            person_id,
            display_name: None,
        }),
        None => {
            if matches!(message.body, MessageBody::Direct { .. }) {
                Err(DirectReadFailure::from_store(corrupt(
                    "mail_messages.sender",
                )))
            } else {
                Ok(ResolvedSender::Central {})
            }
        }
    }
}

#[cfg(test)]
#[path = "direct_store_sender_test.rs"]
mod tests;
