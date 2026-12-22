//! The store's command reads and body writes (M19, R60, R62, R72, R75, R78, R79). Every read
//! goes through the log's one connection between forced saves.

use sqlx::Row;
use switchboard_session_payloads::{
    BodyBlobId, CommandReceiptState, CommandRefusalCode, ItemId, Sha512Hex, TurnId,
};

use crate::{
    SessionLogEventPayload, SessionLogHistoryId, SessionLogKey, SessionLogStore,
    SessionLogStoreError,
    body_blobs::{self, BodyBlobInput, BodyBlobRead},
    command_events::{
        AdmittedPart, CommandEvent, CommandReceipt, PromptVerb, ReceiptAction, WaitingState,
    },
    command_projection::{decode_state, sender_last_sequence, stored_state},
    session_rows::{stored_count, stored_flag},
    waiting_list::{WaitingEntry, WaitingList},
};

/// One request's standing as the receipt index keeps it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StoredReceipt {
    pub request_id: String,
    pub sender_person_id: String,
    /// `None` for a retired request id, which names no content.
    pub content_sha512: Option<Sha512Hex>,
    pub state: CommandReceiptState,
    /// The first receipt event's number.
    pub receipt_event_number: u64,
    /// The newest receipt event's number.
    pub latest_event_number: u64,
    pub turn_id: Option<String>,
    pub refusal: Option<CommandRefusalCode>,
}

/// A prompt the agent took that no agent output has yet been seen answering (R62): its
/// receipt reads `placed`. Read from its own receipt and placement events, so a Router that
/// restarted awaits its answer again.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PlacedUnseenPrompt {
    pub request_id: String,
    /// The verb it was admitted with; a steer names the turn it was sent into.
    pub verb: PromptVerb,
    /// The turn the agent took it into.
    pub turn_id: TurnId,
    /// The id of the user message it became.
    pub user_item_id: ItemId,
}

/// The Router's own title for a session (R75), and which title event Central last matched.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StoredTitle {
    pub session_key: SessionLogKey,
    pub title: String,
    pub title_event_number: u64,
    pub central_published_event_number: Option<u64>,
}

impl StoredTitle {
    /// Whether Central's list still needs this title.
    #[must_use]
    pub fn needs_publish(&self) -> bool {
        self.central_published_event_number != Some(self.title_event_number)
    }
}

const PAGE: u32 = 512;

/// The bytes one waiting prompt's parts hold: a part kept by reference counts its whole body,
/// not its preview, so the waiting caps bound what the list really keeps (R66, A20).
fn waiting_part_bytes(parts: &[AdmittedPart]) -> usize {
    parts
        .iter()
        .map(|part| match part {
            AdmittedPart::Text { text } => text.len(),
            AdmittedPart::ByReference { body_ref, .. } => {
                usize::try_from(body_ref.full_bytes.get()).unwrap_or(usize::MAX)
            }
        })
        .fold(0, usize::saturating_add)
}

impl SessionLogStore {
    /// Flushes one body in its own forced save, before any receipt names it (R78). `false`
    /// when the session has no log.
    pub async fn write_body_blob(
        &mut self,
        input: &BodyBlobInput,
        at_ms: i64,
    ) -> Result<bool, SessionLogStoreError> {
        let mut transaction = sqlx::Connection::begin_with(&mut self.connection, "BEGIN IMMEDIATE")
            .await
            .map_err(SessionLogStoreError::from_sqlx)?;
        let written = body_blobs::insert_body(&mut transaction, input, at_ms).await?;
        transaction
            .commit()
            .await
            .map_err(SessionLogStoreError::from_sqlx)?;
        Ok(written)
    }

    /// Releases a body after the event recording its prompt's end was flushed (R78).
    pub async fn release_body_blob(
        &mut self,
        blob_id: &BodyBlobId,
        at_ms: i64,
    ) -> Result<(), SessionLogStoreError> {
        let mut transaction = sqlx::Connection::begin_with(&mut self.connection, "BEGIN IMMEDIATE")
            .await
            .map_err(SessionLogStoreError::from_sqlx)?;
        body_blobs::release_body(&mut transaction, blob_id, at_ms).await?;
        transaction
            .commit()
            .await
            .map_err(SessionLogStoreError::from_sqlx)
    }

    /// A range of a session's body, or the whole when `max_bytes` is `None`.
    pub async fn read_body_blob(
        &mut self,
        session_key: &SessionLogKey,
        blob_id: &BodyBlobId,
        offset: u64,
        max_bytes: Option<u64>,
    ) -> Result<BodyBlobRead, SessionLogStoreError> {
        body_blobs::read_body(
            &mut self.connection,
            session_key,
            blob_id,
            offset,
            max_bytes,
        )
        .await
    }

    /// A request's standing in a session, if it is on record.
    pub async fn receipt(
        &mut self,
        session_key: &SessionLogKey,
        request_id: &str,
    ) -> Result<Option<StoredReceipt>, SessionLogStoreError> {
        let row = sqlx::query(
            "SELECT receipts.request_id, receipts.sender_person_id, receipts.content_sha512, \
                    receipts.receipt_state, first.event_number, latest.event_number, \
                    receipts.turn_id, receipts.refusal_code \
             FROM session_command_receipts AS receipts \
             JOIN session_headers AS headers ON headers.session_log_id = receipts.session_log_id \
             JOIN session_events AS first ON first.event_id = receipts.receipt_event_id \
             JOIN session_events AS latest ON latest.event_id = receipts.latest_event_id \
             WHERE headers.session_key = ? AND receipts.request_id = ?",
        )
        .bind(session_key.as_str())
        .bind(request_id)
        .fetch_optional(&mut self.connection)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
        row.map(|row| {
            let refusal: Option<String> = row.get(7);
            Ok(StoredReceipt {
                request_id: row.get(0),
                sender_person_id: row.get(1),
                content_sha512: row
                    .try_get::<Option<String>, _>("content_sha512")
                    .map_err(|_| SessionLogStoreError::InvalidRow("content_sha512"))?
                    .map(Sha512Hex::try_from)
                    .transpose()
                    .map_err(|_| SessionLogStoreError::InvalidRow("content_sha512"))?,
                state: decode_state(&row.get::<String, _>(3))?,
                receipt_event_number: stored_count(row.get(4), "event_number")?,
                latest_event_number: stored_count(row.get(5), "event_number")?,
                turn_id: row.get(6),
                refusal: refusal
                    .map(|code| {
                        serde_json::from_value(serde_json::Value::String(code))
                            .map_err(|_| SessionLogStoreError::InvalidRow("refusal_code"))
                    })
                    .transpose()?,
            })
        })
        .transpose()
    }

    /// Every event of the session's current history caused by `request_id`, in order: the
    /// saved answer to a repeat is read from these (R60).
    pub async fn request_events(
        &mut self,
        session_key: &SessionLogKey,
        request_id: &str,
    ) -> Result<Vec<crate::StoredSessionLogEvent>, SessionLogStoreError> {
        let Some(head) = self.head(session_key).await? else {
            return Ok(Vec::new());
        };
        let rows = sqlx::query(
            "SELECT event_id, event_number, format_version, encoding, event_kind, request_id, body \
             FROM session_events WHERE history_id = ? AND request_id = ? ORDER BY event_number",
        )
        .bind(head.history_id.as_str())
        .bind(request_id)
        .fetch_all(&mut self.connection)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
        rows.into_iter()
            .map(|row| {
                Ok(crate::StoredSessionLogEvent {
                    event_id: crate::SessionLogEventId::from_stored(row.get(0))?,
                    history_id: head.history_id.clone(),
                    event_number: stored_count(row.get(1), "event_number")?,
                    record: self
                        .codec
                        .decode(row.get(2), row.get(3), row.get(4), row.get(5), row.get(6))
                        .map_err(SessionLogStoreError::Decode)?,
                })
            })
            .collect()
    }

    /// Every prompt of the session's current history whose receipt reads `placed`, in the
    /// order they were placed (R62). A placed receipt's newest event is its placement, so the
    /// turn and user message come from that event and the verb from the receipt that opened it.
    pub async fn placed_unseen_prompts(
        &mut self,
        session_key: &SessionLogKey,
    ) -> Result<Vec<PlacedUnseenPrompt>, SessionLogStoreError> {
        let rows = sqlx::query(
            "SELECT receipts.request_id, \
                    opened.format_version, opened.encoding, opened.event_kind, opened.body, \
                    placed.format_version, placed.encoding, placed.event_kind, placed.body \
             FROM session_command_receipts AS receipts \
             JOIN session_headers AS headers ON headers.session_log_id = receipts.session_log_id \
             JOIN session_events AS opened ON opened.event_id = receipts.receipt_event_id \
             JOIN session_events AS placed ON placed.event_id = receipts.latest_event_id \
             WHERE headers.session_key = ? AND receipts.receipt_state = ? \
               AND placed.history_id = headers.current_history_id \
             ORDER BY placed.event_number",
        )
        .bind(session_key.as_str())
        .bind(stored_state(CommandReceiptState::Placed))
        .fetch_all(&mut self.connection)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
        rows.into_iter()
            .map(|row| {
                let request_id: String = row.get(0);
                let opened = self
                    .codec
                    .decode(
                        row.get(1),
                        row.get(2),
                        row.get(3),
                        request_id.clone(),
                        row.get(4),
                    )
                    .map_err(SessionLogStoreError::Decode)?;
                let placed = self
                    .codec
                    .decode(
                        row.get(5),
                        row.get(6),
                        row.get(7),
                        request_id.clone(),
                        row.get(8),
                    )
                    .map_err(SessionLogStoreError::Decode)?;
                let SessionLogEventPayload::Command {
                    command:
                        CommandEvent::Received { receipt } | CommandEvent::Queued { receipt, .. },
                } = opened.payload
                else {
                    return Err(SessionLogStoreError::InvalidRow("placed prompt's receipt"));
                };
                let CommandReceipt {
                    action: ReceiptAction::Prompt { prompt },
                    ..
                } = receipt
                else {
                    return Err(SessionLogStoreError::InvalidRow("placed prompt's action"));
                };
                let SessionLogEventPayload::Command {
                    command: CommandEvent::Placed { turn_id, item_id },
                } = placed.payload
                else {
                    return Err(SessionLogStoreError::InvalidRow(
                        "placed prompt's placement",
                    ));
                };
                Ok(PlacedUnseenPrompt {
                    request_id,
                    verb: prompt.verb,
                    turn_id,
                    user_item_id: item_id,
                })
            })
            .collect()
    }

    /// Every session whose current history holds a prompt the agent took into a turn and no
    /// output has yet been seen answering (R62), so a Router that restarted watches its agent
    /// output again without waiting to be asked about the session.
    pub async fn sessions_with_placed_prompts(
        &mut self,
    ) -> Result<Vec<SessionLogKey>, SessionLogStoreError> {
        let keys: Vec<String> = sqlx::query_scalar(
            "SELECT DISTINCT headers.session_key \
             FROM session_command_receipts AS receipts \
             JOIN session_headers AS headers ON headers.session_log_id = receipts.session_log_id \
             JOIN session_events AS placed ON placed.event_id = receipts.latest_event_id \
             WHERE receipts.receipt_state = ? AND receipts.turn_id IS NOT NULL \
               AND placed.history_id = headers.current_history_id \
             ORDER BY headers.session_key",
        )
        .bind(stored_state(CommandReceiptState::Placed))
        .fetch_all(&mut self.connection)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
        Ok(keys.into_iter().map(SessionLogKey::new).collect())
    }

    /// The next fixed place an item may be given in the session's current history.
    pub async fn next_item_place(
        &mut self,
        session_key: &SessionLogKey,
    ) -> Result<Option<u64>, SessionLogStoreError> {
        let place: Option<i64> = sqlx::query_scalar(
            "SELECT histories.next_item_place FROM session_headers AS headers \
             JOIN session_histories AS histories ON histories.history_id = headers.current_history_id \
             WHERE headers.session_key = ?",
        )
        .bind(session_key.as_str())
        .fetch_optional(&mut self.connection)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
        place
            .map(|place| stored_count(place, "next_item_place"))
            .transpose()
    }

    /// The session's waiting list now, from its index, first in first out (R66).
    pub async fn waiting_prompts(
        &mut self,
        session_key: &SessionLogKey,
    ) -> Result<Vec<WaitingEntry>, SessionLogStoreError> {
        let rows = sqlx::query(
            "SELECT waiting.request_id, waiting.queue_order, waiting.entry_version, waiting.paused, \
                    events.event_number, events.format_version, events.encoding, events.event_kind, \
                    events.request_id, events.body \
             FROM session_waiting_prompts AS waiting \
             JOIN session_headers AS headers ON headers.session_log_id = waiting.session_log_id \
             JOIN session_events AS events ON events.event_id = waiting.queued_event_id \
             WHERE headers.session_key = ? ORDER BY waiting.queue_order",
        )
        .bind(session_key.as_str())
        .fetch_all(&mut self.connection)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
        rows.into_iter()
            .map(|row| {
                let record = self
                    .codec
                    .decode(row.get(5), row.get(6), row.get(7), row.get(8), row.get(9))
                    .map_err(SessionLogStoreError::Decode)?;
                let SessionLogEventPayload::Command {
                    command:
                        CommandEvent::Queued {
                            receipt:
                                crate::command_events::CommandReceipt {
                                    action: crate::command_events::ReceiptAction::Prompt { prompt },
                                    ..
                                },
                            authority,
                            ..
                        },
                } = record.payload
                else {
                    return Err(SessionLogStoreError::InvalidRow(
                        "waiting entry's queued event",
                    ));
                };
                Ok(WaitingEntry {
                    request_id: row
                        .get::<String, _>(0)
                        .parse()
                        .map_err(|_| SessionLogStoreError::InvalidRow("waiting request_id"))?,
                    order: u32::try_from(row.get::<i64, _>(1))
                        .map_err(|_| SessionLogStoreError::InvalidRow("queue_order"))?,
                    version: u32::try_from(row.get::<i64, _>(2))
                        .map_err(|_| SessionLogStoreError::InvalidRow("entry_version"))?,
                    state: if stored_flag(row.get(3), "paused")? {
                        WaitingState::Paused
                    } else {
                        WaitingState::Queued
                    },
                    prompt,
                    authority,
                    queued_event_number: stored_count(row.get(4), "event_number")?,
                })
            })
            .collect()
    }

    /// The waiting list of `history_id` as of saved event `as_of`, folded from its receipt
    /// events alone, so a prompt placed at or before `as_of` is never listed (R72).
    pub async fn waiting_prompts_as_of(
        &mut self,
        history_id: &SessionLogHistoryId,
        as_of: u64,
    ) -> Result<Vec<WaitingEntry>, SessionLogStoreError> {
        let mut list = WaitingList::default();
        let mut after = 0;
        while after < as_of {
            let rows = sqlx::query(
                "SELECT event_number, format_version, encoding, event_kind, request_id, body \
                 FROM session_events WHERE history_id = ? AND event_number > ? AND event_number <= ? \
                   AND event_kind = 'command' ORDER BY event_number LIMIT ?",
            )
            .bind(history_id.as_str())
            .bind(i64::try_from(after).unwrap_or(i64::MAX))
            .bind(i64::try_from(as_of).unwrap_or(i64::MAX))
            .bind(i64::from(PAGE))
            .fetch_all(&mut self.connection)
            .await
            .map_err(SessionLogStoreError::from_sqlx)?;
            let Some(last) = rows.last() else { break };
            after = stored_count(last.get(0), "event_number")?;
            for row in rows {
                let number = stored_count(row.get(0), "event_number")?;
                let request_id: String = row.get(4);
                let record = self
                    .codec
                    .decode(
                        row.get(1),
                        row.get(2),
                        row.get(3),
                        request_id.clone(),
                        row.get(5),
                    )
                    .map_err(SessionLogStoreError::Decode)?;
                if let SessionLogEventPayload::Command { command } = &record.payload {
                    list.apply(&request_id, number, command);
                }
            }
        }
        Ok(list.entries())
    }

    /// The session's waiting list rebuilt from its current history's receipt events alone.
    pub async fn rebuild_waiting_prompts_from_log(
        &mut self,
        session_key: &SessionLogKey,
    ) -> Result<Vec<WaitingEntry>, SessionLogStoreError> {
        let Some(head) = self.head(session_key).await? else {
            return Ok(Vec::new());
        };
        self.waiting_prompts_as_of(&head.history_id, head.newest_event_number)
            .await
    }

    /// The bytes every waiting entry of every session holds, queued or paused (R66, A20): the
    /// whole body for a part kept by reference, the text for a part sent inline. A waiting row
    /// whose queued event is not a queued prompt is refused, never counted as empty.
    pub async fn total_waiting_bytes(&mut self) -> Result<usize, SessionLogStoreError> {
        let rows = sqlx::query(
            "SELECT events.format_version, events.encoding, events.event_kind, events.request_id, \
                    events.body \
             FROM session_waiting_prompts AS waiting \
             JOIN session_events AS events ON events.event_id = waiting.queued_event_id",
        )
        .fetch_all(&mut self.connection)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
        let mut total: usize = 0;
        for row in rows {
            let record = self
                .codec
                .decode(row.get(0), row.get(1), row.get(2), row.get(3), row.get(4))
                .map_err(|_| SessionLogStoreError::InvalidRow("waiting entry's queued event"))?;
            let SessionLogEventPayload::Command {
                command:
                    CommandEvent::Queued {
                        receipt:
                            CommandReceipt {
                                action: ReceiptAction::Prompt { prompt },
                                ..
                            },
                        ..
                    },
            } = record.payload
            else {
                return Err(SessionLogStoreError::InvalidRow(
                    "waiting entry's queued event",
                ));
            };
            total = total.saturating_add(waiting_part_bytes(&prompt.parts));
        }
        Ok(total)
    }

    /// The next FIFO place for a new waiting entry in the session.
    pub async fn next_queue_order(
        &mut self,
        session_key: &SessionLogKey,
    ) -> Result<u32, SessionLogStoreError> {
        let newest: Option<i64> = sqlx::query_scalar(
            "SELECT MAX(waiting.queue_order) FROM session_waiting_prompts AS waiting \
             JOIN session_headers AS headers ON headers.session_log_id = waiting.session_log_id \
             WHERE headers.session_key = ?",
        )
        .bind(session_key.as_str())
        .fetch_one(&mut self.connection)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
        let newest = u32::try_from(newest.unwrap_or(0))
            .map_err(|_| SessionLogStoreError::InvalidRow("queue_order"))?;
        Ok(newest.saturating_add(1))
    }

    /// The sender's last admitted prompt sequence in the session, 0 before the first (R69).
    pub async fn sender_last_sequence(
        &mut self,
        session_key: &SessionLogKey,
        sender: &str,
    ) -> Result<u64, SessionLogStoreError> {
        let session_log_id: Option<String> =
            sqlx::query_scalar("SELECT session_log_id FROM session_headers WHERE session_key = ?")
                .bind(session_key.as_str())
                .fetch_optional(&mut self.connection)
                .await
                .map_err(SessionLogStoreError::from_sqlx)?;
        match session_log_id {
            Some(id) => sender_last_sequence(&mut self.connection, &id, sender).await,
            None => Ok(0),
        }
    }

    /// The Router's title for one session, if it has one.
    pub async fn latest_title(
        &mut self,
        session_key: &SessionLogKey,
    ) -> Result<Option<StoredTitle>, SessionLogStoreError> {
        Ok(self.titles(Some(session_key)).await?.into_iter().next())
    }

    /// Every title Central's list does not yet match, for the retried publish (R75).
    pub async fn unpublished_titles(&mut self) -> Result<Vec<StoredTitle>, SessionLogStoreError> {
        Ok(self
            .titles(None)
            .await?
            .into_iter()
            .filter(StoredTitle::needs_publish)
            .collect())
    }

    async fn titles(
        &mut self,
        session_key: Option<&SessionLogKey>,
    ) -> Result<Vec<StoredTitle>, SessionLogStoreError> {
        let rows = sqlx::query(
            "SELECT headers.session_key, titles.title, titles.title_event_number, \
                    titles.central_published_event_number \
             FROM session_titles AS titles \
             JOIN session_headers AS headers ON headers.session_log_id = titles.session_log_id \
             WHERE (? IS NULL OR headers.session_key = ?) ORDER BY titles.title_row_id",
        )
        .bind(session_key.map(SessionLogKey::as_str))
        .bind(session_key.map(SessionLogKey::as_str))
        .fetch_all(&mut self.connection)
        .await
        .map_err(SessionLogStoreError::from_sqlx)?;
        rows.into_iter()
            .map(|row| {
                Ok(StoredTitle {
                    session_key: SessionLogKey::new(row.get::<String, _>(0)),
                    title: row.get(1),
                    title_event_number: stored_count(row.get(2), "title_event_number")?,
                    central_published_event_number: row
                        .get::<Option<i64>, _>(3)
                        .map(|number| stored_count(number, "central_published_event_number"))
                        .transpose()?,
                })
            })
            .collect()
    }

    /// Records that Central's list matches the title event `title_event_number`.
    pub async fn mark_title_published(
        &mut self,
        session_key: &SessionLogKey,
        title_event_number: u64,
        at_ms: i64,
    ) -> Result<(), SessionLogStoreError> {
        sqlx::query(
            "UPDATE session_titles SET central_published_event_number = ?, updated_at = ? \
             WHERE session_log_id = (SELECT session_log_id FROM session_headers WHERE session_key = ?) \
               AND title_event_number = ?",
        )
        .bind(i64::try_from(title_event_number).unwrap_or(i64::MAX))
        .bind(at_ms)
        .bind(session_key.as_str())
        .bind(i64::try_from(title_event_number).unwrap_or(i64::MAX))
        .execute(&mut self.connection)
        .await
        .map(|_| ())
        .map_err(SessionLogStoreError::from_sqlx)
    }
}
