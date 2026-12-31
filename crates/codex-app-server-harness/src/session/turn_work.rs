//! The writer publishes each taken input once. Recovery consults the persisted client id.
use super::live_session::{PendingPrompt, Reader, TurnError};
use crate::projection::{item_projection, thread_history::History};
use crate::session::{
    connection::Failure,
    session_machines::{TurnEvent, TurnState},
    work_frame::{InputKind, Work},
};
use serde_json::{Value, json};
use session_event_model::HarnessRequestPayloads;
use switchboard_harness_contracts::{
    DispatchResult, PromptCompletion, ProviderWireFailure, ProviderWireFailureKind,
    SteerIdlePolicy, StopReason, TurnId, WireOutcome, WorkReply,
};
use vendor_protocol::codex::{TurnInterruptParams, TurnStartParams, TurnSteerParams};

fn turn_error_message(payload: &Value) -> Option<String> {
    const LIMIT: usize = 384;
    let message = payload.pointer("/error/message")?.as_str()?.trim();
    // Some providers put a complete error response in the message string.
    // Read only its message, never the other fields in the response.
    let envelope = if message.starts_with('{') {
        serde_json::from_str::<Value>(message).ok()
    } else {
        None
    };
    let message = match &envelope {
        Some(value) => value
            .pointer("/error/message")
            .or_else(|| value.get("message"))?
            .as_str()?,
        None => message,
    };
    let normalized: String = message
        .chars()
        .filter(|ch| *ch != '\0')
        .map(|ch| {
            if ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}') {
                ' '
            } else {
                ch
            }
        })
        .collect();
    let mut rest = normalized.trim();
    let mut detail = String::with_capacity(rest.len().min(LIMIT));
    let mut boundary = true;
    let mut in_scheme = false;
    while let Some(ch) = rest.chars().next() {
        // Match against the complete input. Only the sanitized output has a byte budget.
        if boundary
            && let Some((prefix, replacement, tail)) = diagnostic_redaction(rest, !in_scheme)
        {
            if detail.len() + prefix.len() + replacement.len() > LIMIT {
                break;
            }
            detail.push_str(prefix);
            detail.push_str(replacement);
            rest = tail;
            in_scheme = false;
        } else {
            detail.push(ch);
            rest = rest.strip_prefix(ch)?;
            boundary = !ch.is_alphanumeric();
            // A scheme can include punctuation. Check the entire run only at its start.
            in_scheme = ch.is_ascii_alphabetic() || (in_scheme && scheme_char(ch));
        }
        if detail.len() >= LIMIT {
            detail.truncate(detail.floor_char_boundary(LIMIT));
            break;
        }
    }
    detail.truncate(detail.trim_end().len());
    (!detail.is_empty()).then_some(detail)
}

fn scheme_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '+' | '-' | '.')
}

/// Keep the field name and surrounding prose, skipping only the sensitive span.
fn diagnostic_redaction(text: &str, scheme_start: bool) -> Option<(&str, &'static str, &str)> {
    if !text.starts_with(|ch: char| ch.is_ascii_alphabetic()) {
        return None;
    }
    if (scheme_start && text.trim_start_matches(scheme_char).starts_with("://"))
        || strip_label(text, "data:")
            .is_some_and(|payload| !payload.is_empty() && !payload.starts_with(char::is_whitespace))
    {
        return Some(("", "[url]", after_token(text)?));
    }
    if strip_label(text, "sk-").is_some() {
        return Some(("", "[redacted]", after_token(text)?));
    }
    if let Some(rest) = after_jwt(text) {
        return Some(("", "[redacted]", rest));
    }
    let value = authorization_value(text).or_else(|| field_value(text))?;
    let prefix = text.get(..text.len() - value.len())?;
    // An Authorization field includes both the scheme and its credentials.
    let secret = authorization_value(value).unwrap_or(value);
    if let Some(quote @ ('"' | '\'')) = secret.chars().next() {
        let quoted = secret.strip_prefix(quote)?;
        return Some((
            text.get(..text.len() - quoted.len())?,
            "[redacted]",
            closing_quote(quoted, quote),
        ));
    }
    let tail = if strip_label(text, "cookie").is_some() {
        let mut tail = after_cookie_pair(secret)?;
        // Cookie headers can carry several semicolon-separated pairs.
        while let Some(pair) = tail.strip_prefix(';').map(str::trim_start)
            && cookie_value(pair).is_some()
        {
            tail = after_cookie_pair(pair)?;
        }
        tail
    } else {
        after_secret(secret)?
    };
    Some((prefix, "[redacted]", tail))
}

fn strip_label<'a>(text: &'a str, label: &str) -> Option<&'a str> {
    let (name, rest) = text.split_at_checked(label.len())?;
    name.eq_ignore_ascii_case(label).then_some(rest)
}

fn authorization_value(text: &str) -> Option<&str> {
    let rest = strip_label(text, "bearer").or_else(|| strip_label(text, "basic"))?;
    rest.strip_prefix(char::is_whitespace).map(str::trim_start)
}

fn field_value(text: &str) -> Option<&str> {
    let field = [
        "token",
        "secret",
        "password",
        "api_key",
        "api-key",
        "api key",
        "authorization",
        "cookie",
        "oauth_token",
        "access_token",
        "auth_token",
    ]
    .into_iter()
    .find_map(|key| strip_label(text, key))?;
    let separator = field
        .strip_prefix(['"', '\''])
        .unwrap_or(field)
        .trim_start();

    Some(separator.strip_prefix(['=', ':'])?.trim_start())
}

fn cookie_value(pair: &str) -> Option<&str> {
    pair.trim_start_matches(|ch: char| !ch.is_whitespace() && !matches!(ch, ';' | '='))
        .strip_prefix('=')
}

fn after_cookie_pair(text: &str) -> Option<&str> {
    if let Some(quoted) = cookie_value(text).and_then(|value| value.strip_prefix('"')) {
        let tail = closing_quote(quoted, '"');
        return Some(tail.strip_prefix('"').unwrap_or(tail));
    }
    if let Some((pair, _)) = text.split_once(';')
        && !pair.contains(char::is_whitespace)
    {
        return text.strip_prefix(pair);
    }
    after_token(text)
}

fn closing_quote(text: &str, quote: char) -> &str {
    let mut escaped = false;
    for (offset, ch) in text.char_indices() {
        if !escaped && ch == quote {
            return text.get(offset..).unwrap_or_default();
        }
        escaped = !escaped && ch == '\\';
    }
    // An unterminated quoted value has no safe suffix.
    ""
}

fn after_secret(text: &str) -> Option<&str> {
    let word = text.split_whitespace().next()?;
    // Adjacent fields can carry their own quoted values, including spaces.
    for (offset, _) in word.match_indices([',', ';']) {
        let tail = text.get(offset..)?;
        if field_value(tail.get(1..)?).is_some() {
            return Some(tail);
        }
    }
    after_token(text)
}

fn after_token(text: &str) -> Option<&str> {
    let word = text.split_whitespace().next()?;
    let token =
        word.trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '}', '"', '\'', '>']);
    text.strip_prefix(token)
}

fn after_jwt(text: &str) -> Option<&str> {
    let part = |ch: char| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_');
    let mut rest = text.strip_prefix("eyJ")?.trim_start_matches(part);
    for _ in 0..2 {
        rest = rest
            .strip_prefix('.')?
            .strip_prefix(part)?
            .trim_start_matches(part);
    }
    Some(rest)
}

impl TurnError {
    pub(super) fn from_report(payload: &Value) -> Self {
        // Codex nests the upstream HTTP status inside the error-info variant.
        let error = payload.get("error");
        let status = error.and_then(|e| e.get("httpStatusCode")).or_else(|| {
            error?
                .get("codexErrorInfo")?
                .as_object()?
                .values()
                .find_map(|details| details.get("httpStatusCode"))
        });
        Self {
            message: turn_error_message(payload),
            http_status: status
                .and_then(Value::as_i64)
                .filter(|code| (100..=599).contains(code)),
        }
    }
}

impl PendingPrompt {
    fn settle(self, outcome: WireOutcome<PromptCompletion>) {
        self.reply
            .send(WorkReply::Dispatch(DispatchResult::PromptFinished {
                authorization: self.auth,
                outcome,
            }))
    }
}

impl<P: HarnessRequestPayloads> Reader<P> {
    pub(super) async fn interrupt_turn(&mut self, id: &str) -> Result<(), Failure> {
        let params = json!({"threadId": self.held.session.0, "turnId": id});
        match self
            .held
            .connection
            .request::<TurnInterruptParams>(params)
            .await
        {
            Ok(_) | Err(Failure::Refused(..)) => Ok(()),
            Err(error) => Err(error),
        }
    }

    pub(crate) fn settle_unknown(&mut self) {
        if let Some(pending) = self.prompt.take() {
            pending.settle(WireOutcome::Unknown)
        }
    }
    pub(crate) fn recover_prompt(&mut self, history: &History) {
        let Some(pending) = &self.prompt else { return };
        if self.native.is_some() {
            return;
        }
        let Some(client_id) = &pending.client_id else {
            self.settle_unknown();
            return;
        };
        let id = history
            .items
            .iter()
            .find(|row| {
                row.pointer("/item/type").unwrap_or(&Value::Null) == "userMessage"
                    && row.pointer("/item/clientId").and_then(Value::as_str)
                        == Some(client_id.as_str())
            })
            .and_then(|row| row["turnId"].as_str());
        if let Some(id) = id {
            self.materialized = true;
            self.native = Some(id.to_owned());
            self.turn.advance(TurnEvent::Ours);
        } else {
            self.settle_unknown()
        }
    }
    pub(super) async fn publish_failure(
        &mut self,
        id: &str,
        turn: &Value,
    ) -> Result<Option<ProviderWireFailure>, Failure> {
        let previous = std::mem::take(&mut self.terminal_error);
        if turn["status"] != "failed" {
            return Ok(None);
        }
        let terminal = TurnError::from_report(turn);
        let message = terminal
            .message
            .or(previous.message)
            .unwrap_or_else(|| "Codex turn failed".into());
        let code = terminal
            .http_status
            .or(previous.http_status)
            .unwrap_or(-32000);
        let correlation_id = (self.held.connection.inputs.next_id)();
        tracing::warn!(%correlation_id, code, detail=%message, "Codex turn failed");
        let notice = item_projection::session_notice(&format!("{id}/turn-error"), message);
        self.flush(Some(id), notice).await?;
        // A failed turn may have executed tools, even on an auth or quota failure.
        Ok(Some(ProviderWireFailure {
            kind: ProviderWireFailureKind::Rejected,
            code,
            correlation_id,
        }))
    }

    pub(super) fn complete(&mut self, turn: &Value, failure: Option<ProviderWireFailure>) {
        let Some(mut pending) = self.prompt.take() else {
            return;
        };
        if let Some(failure) = failure {
            pending
                .reply
                .send(WorkReply::Dispatch(DispatchResult::PromptFailed {
                    authorization: pending.auth,
                    failure,
                }));
            return;
        }
        if let Some(text) = turn["items"]
            .as_array()
            .and_then(|items| {
                items
                    .iter()
                    .rev()
                    .find(|item| item["type"] == "agentMessage")
            })
            .and_then(|item| item["text"].as_str())
        {
            pending.response = text.to_owned();
        }
        let reason = match turn["status"].as_str() {
            Some("completed") => StopReason::EndTurn,
            Some("interrupted") => StopReason::Cancelled,
            _ => {
                pending.settle(WireOutcome::Unknown);
                return;
            }
        };
        let response = std::mem::take(&mut pending.response);
        pending.settle(WireOutcome::Confirmed(PromptCompletion {
            stop_reason: reason,
            local_cause: None,
            response,
        }))
    }
    pub(crate) async fn dispatch(&mut self, work: Work) -> Result<(), Failure> {
        let thread = self.held.session.0.clone();
        let link = &mut self.held.connection;
        match work {
            Work::SetSetting {
                auth,
                kind,
                value,
                reply,
            } => {
                let observation = self.held.settings.apply(kind, value);
                reply.send(WorkReply::Dispatch(DispatchResult::SettingFinished {
                    authorization: auth,
                    observation,
                }));
            }
            Work::Compact { auth, turn, reply } => {
                if self.turn != TurnState::Idle || self.prompt.is_some() {
                    reply.send(WorkReply::Dispatch(DispatchResult::PromptFinished {
                        authorization: auth,
                        outcome: WireOutcome::Refused,
                    }));
                    return Ok(());
                }
                // The RPC only acknowledges the request. The next turn/started supplies its id.
                let pending = PendingPrompt {
                    auth,
                    turn,
                    reply,
                    client_id: None,
                    interrupt_requested: false,
                    response: String::new(),
                };
                match link
                    .request::<vendor_protocol::codex::ThreadCompactStartParams>(
                        json!({"threadId":thread}),
                    )
                    .await
                {
                    Ok(_) => self.prompt = Some(pending),
                    Err(Failure::Refused(..)) => pending.settle(WireOutcome::Refused),
                    Err(error) => {
                        pending.settle(WireOutcome::Unknown);
                        return Err(error);
                    }
                }
            }
            Work::Interrupt(turn) => {
                if let Some(pending) = self.prompt.as_mut().filter(|pending| pending.turn == turn) {
                    if self.native.is_none() {
                        pending.interrupt_requested = true;
                        return Ok(());
                    }
                } else if self.turn != TurnState::PairedClientTurn
                    || !self
                        .observed_lease
                        .matches(switchboard_harness_contracts::ExactTurn {
                            run: self.run,
                            turn,
                        })
                {
                    return Ok(());
                }
                if let Some(id) = self.native.clone() {
                    self.interrupt_turn(&id).await?;
                }
            }
            Work::Input {
                auth,
                turn,
                kind: InputKind::Prompt,
                input,
                reply,
            } => {
                if self.turn != TurnState::Idle
                    || self.prompt.is_some()
                    || (!self.held.settings.accepts_images()
                        && input.iter().any(|item| item["type"] == "image"))
                {
                    reply.send(WorkReply::Dispatch(DispatchResult::PromptFinished {
                        authorization: auth,
                        outcome: WireOutcome::Refused,
                    }));
                    return Ok(());
                }
                let client_id = (link.inputs.next_id)().to_string();
                self.prompt = Some(PendingPrompt {
                    turn,
                    auth,
                    client_id: Some(client_id.clone()),
                    interrupt_requested: false,
                    reply,
                    response: String::new(),
                });
                match link
                    .request::<TurnStartParams>(self.held.settings.turn_parameters(
                        json!({"threadId":thread,"input":input,"clientUserMessageId":client_id}),
                    )?)
                    .await
                {
                    Ok(result) => {
                        let native = result
                            .pointer("/turn/id")
                            .unwrap_or(&Value::Null)
                            .as_str()
                            .filter(|id| !id.is_empty())
                            .ok_or(Failure::Invalid)?;
                        self.materialized = true;
                        self.native = Some(native.into());
                        self.turn.advance(TurnEvent::Ours);
                    }
                    Err(Failure::Refused(..)) => {
                        if let Some(p) = self.prompt.take() {
                            p.settle(WireOutcome::Refused)
                        }
                    }
                    Err(err) => return Err(err),
                }
            }
            Work::Input {
                auth,
                turn,
                kind: InputKind::Steer(idle),
                input,
                reply,
            } => {
                let Some(target) = self.native.as_ref() else {
                    let result = match idle {
                        SteerIdlePolicy::Refuse => DispatchResult::SteerNeedsPrompt(auth),
                        SteerIdlePolicy::AllowOwnerPrompt => DispatchResult::PromptRequired {
                            authorization: auth,
                            replacement_turn: TurnId((link.inputs.next_id)()),
                        },
                    };
                    reply.send(WorkReply::Dispatch(result));
                    return Ok(());
                };
                if self.prompt.as_ref().is_none_or(|p| p.turn != turn) {
                    reply.send(WorkReply::Dispatch(DispatchResult::SteerFinished {
                        authorization: auth,
                        outcome: WireOutcome::Refused,
                    }));
                    return Ok(());
                };
                let client_id = (link.inputs.next_id)().to_string();
                let params = json!({
                    "threadId":thread, "input":input,
                    "expectedTurnId":target, "clientUserMessageId":client_id
                });
                let result = link.request::<TurnSteerParams>(params).await;
                match result {
                    Ok(value)
                        if value.get("turnId").and_then(Value::as_str) == Some(target.as_str()) =>
                    {
                        reply.send(WorkReply::Dispatch(DispatchResult::SteerFinished {
                            authorization: auth,
                            outcome: WireOutcome::Confirmed(()),
                        }))
                    }
                    Err(Failure::Refused(-32600, _)) => {
                        reply.send(WorkReply::Dispatch(DispatchResult::SteerFinished {
                            authorization: auth,
                            outcome: WireOutcome::Refused,
                        }));
                    }
                    other => {
                        reply.send(WorkReply::Dispatch(DispatchResult::SteerFinished {
                            authorization: auth,
                            outcome: WireOutcome::Unknown,
                        }));
                        other?;
                    }
                }
            }
        }
        Ok(())
    }
}
