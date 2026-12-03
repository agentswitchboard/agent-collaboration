//! Resolve present sender facts on the owning executor.
use crate::DirectReadFailure;
use central_storage::{CorruptReason, StoreFailure};
use fleet_lent_transaction::CentralTransaction;
use fleet_runtime_ports::workspace_decode_error::corrupt;
use sqlx::{ColumnIndex, Database, Decode, Encode, IntoArguments, Type};
use workspace_model::{
    ActorIdentityId, Identity, ResolvedSender,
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
    identity_kind: String,
    identity: String,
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
            "src/queries/read_message_sender_switchboard_bot.sql",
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
    row.map(|row| {
        let identity: Identity = serde_json::from_str(&row.identity)
            .map_err(|_| corrupt("access_actor_identities.identity"))?;
        if row.identity_kind != identity.stored_kind() {
            return Err(corrupt("access_actor_identities.identity_kind"));
        }
        Ok(identity)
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
        None | Some(Identity::RouterComponent { .. }) => {
            if matches!(message.body, MessageBody::Direct { .. }) {
                if let MessageSender::Actor(actor) = &message.sender {
                    let bot_row: Option<StoredBotActorKind> =
                        bot_actor_query!(bind_sender_lookup, actor)
                            .fetch_optional(tx.executor())
                            .await
                            .map_err(|error| {
                                classify_sender_sql_error(error, "actor_identities.actor_kind")
                            })?;
                    if let Some(row) = bot_row {
                        if row.actor_kind != "switchboard_bot" {
                            return Err(DirectReadFailure::from_store(corrupt(
                                "actor_identities.actor_kind",
                            )));
                        }
                        return Ok(ResolvedSender::Central {});
                    }
                }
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
