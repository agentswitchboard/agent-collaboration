//! Resolve present sender facts on the owning executor.
use crate::DirectReadFailure;
use central_storage::CorruptReason;
use fleet_lent_transaction::CentralTransaction;
use fleet_runtime_ports::workspace_decode_error::corrupt;
use sqlx::{ColumnIndex, Database, Decode, Encode, IntoArguments, Type};
use workspace_ids::{CentralSessionId, PersonId, SessionRef};
use workspace_model::{
    ActorIdentityId, ResolvedSender,
    central_mail::{MessageBody, MessageRecord, MessageSender},
};

fn classify_sender_sql_error(
    error: sqlx::Error,
    fallback_column: &'static str,
) -> DirectReadFailure {
    match error {
        sqlx::Error::ColumnDecode { index, .. } => DirectReadFailure::Corrupt {
            reason: CorruptReason::BadValue { column: index },
        },
        sqlx::Error::Decode(_)
        | sqlx::Error::ColumnNotFound(_)
        | sqlx::Error::ColumnIndexOutOfBounds { .. }
        | sqlx::Error::TypeNotFound { .. } => {
            DirectReadFailure::from_store(corrupt(fallback_column))
        }
        _ => DirectReadFailure::Unavailable,
    }
}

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

#[derive(sqlx::FromRow)]
struct StoredBotActorKind {
    actor_kind: String,
}

macro_rules! actor_query {
    ($emit:ident, $actor:expr) => {
        $emit!(
            "src/queries/read_message_sender_session.sql",
            $actor.to_string()
        )
    };
}
macro_rules! bot_actor_query {
    ($emit:ident, $actor:expr) => {
        $emit!(
            "src/queries/read_message_sender_workspace_bot.sql",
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

pub(crate) enum DirectSender {
    Session {
        session_id: CentralSessionId,
        address: SessionRef,
    },
    Person(PersonId),
    WorkspaceBot,
}

pub(crate) async fn read_direct_sender<T: CentralTransaction>(
    tx: &mut T,
    actor: &ActorIdentityId,
) -> Result<DirectSender, DirectReadFailure>
where
    <T::Database as Database>::Arguments: IntoArguments<T::Database>,
    String: Type<T::Database> + for<'q> Encode<'q, T::Database> + for<'r> Decode<'r, T::Database>,
    for<'r> &'r str: ColumnIndex<<T::Database as Database>::Row>,
{
    let row: Option<StoredSender> = actor_query!(bind_sender_lookup, actor)
        .fetch_optional(tx.executor())
        .await
        .map_err(|error| classify_sender_sql_error(error, "actor_identities.actor_kind"))?;
    let row = row.ok_or_else(|| DirectReadFailure::from_store(corrupt("mail_messages.sender")))?;
    let sender = match row.actor_kind.as_str() {
        "session" if row.person_id.is_empty() => DirectSender::Session {
            session_id: actor.as_str().parse().map_err(|_| {
                DirectReadFailure::from_store(corrupt("actor_machine_sessions.central_session_id"))
            })?,
            address: SessionRef {
                machine_id: row.machine_id.parse().map_err(|_| {
                    DirectReadFailure::from_store(corrupt(
                        "actor_machine_sessions.current_machine_id",
                    ))
                })?,
                session_id: row.agent_session_id.parse().map_err(|_| {
                    DirectReadFailure::from_store(corrupt(
                        "actor_machine_sessions.current_agent_session_id",
                    ))
                })?,
            },
        },
        "person" if row.machine_id.is_empty() && row.agent_session_id.is_empty() => {
            DirectSender::Person(
                row.person_id.parse().map_err(|_| {
                    DirectReadFailure::from_store(corrupt("actor_persons.person_id"))
                })?,
            )
        }
        "workspace_bot"
            if row.machine_id.is_empty()
                && row.agent_session_id.is_empty()
                && row.person_id.is_empty() =>
        {
            let bot: Option<StoredBotActorKind> = bot_actor_query!(bind_sender_lookup, actor)
                .fetch_optional(tx.executor())
                .await
                .map_err(|error| classify_sender_sql_error(error, "actor_identities.actor_kind"))?;
            if !matches!(bot, Some(bot) if bot.actor_kind == "workspace_bot") {
                return Err(DirectReadFailure::from_store(corrupt(
                    "actor_workspace_bots.bot_id",
                )));
            }
            DirectSender::WorkspaceBot
        }
        _ => {
            return Err(DirectReadFailure::from_store(corrupt(
                "actor_identities.actor_kind",
            )));
        }
    };
    Ok(sender)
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
    let MessageSender::Actor(actor) = &message.sender else {
        return if matches!(message.body, MessageBody::Direct { .. }) {
            Err(DirectReadFailure::from_store(corrupt(
                "mail_messages.sender",
            )))
        } else {
            Ok(ResolvedSender::Central {})
        };
    };
    match read_direct_sender(tx, actor).await? {
        DirectSender::Session {
            address: session, ..
        } => {
            let row: Option<StoredLabel> = label_query!(bind_sender_lookup, session.machine_id)
                .fetch_optional(tx.executor())
                .await
                .map_err(|error| classify_sender_sql_error(error, "login_machines.label"))?;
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
        DirectSender::Person(person_id) => Ok(ResolvedSender::Person {
            person_id,
            display_name: None,
        }),
        DirectSender::WorkspaceBot => Ok(ResolvedSender::Central {}),
    }
}

#[cfg(test)]
#[path = "direct_store_sender_test.rs"]
mod tests;
