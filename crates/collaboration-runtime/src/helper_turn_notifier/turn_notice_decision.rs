#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Pure turn-end tracking, notice wording, and deterministic request-id derivation (T-0286).

use super::turn_notice_ports::{
    HelperParentLookup, HelperTurnFact, HelperTurnNoticeWrite, HelperTurnOutcome,
};
use session_event_model::{InputId, LocalCause, StopReason, TurnLostReason};
use sha2::{Digest, Sha512};
use std::{
    borrow::Cow,
    collections::{BTreeMap, HashSet},
};
use workspace_model::{PostText, RequestId, SessionRef};

const REQUEST_ID_DOMAIN: &[u8] = b"switchboard.helper-turn-ended.v1";

/// A non-quiet turn end ready for parent lookup and notice formatting.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HelperTurnEndedCandidate {
    pub session_id: String,
    pub turn_id: String,
    pub outcome: HelperTurnOutcome,
    /// Millisecond timestamp of the turn's start event so normal end, clean stop, and restart
    /// repair derive the exact same deterministic UUIDv7 request id.
    pub started_at_ms: i64,
}

/// Pure result of combining an ended helper turn with its resolved parent and optional title.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum HelperNoticeDecision {
    Send(HelperTurnNoticeWrite),
    Skip,
    LogUnreadableParent { reason: String },
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct OpenTurnState {
    seq: u64,
    started_at_ms: i64,
    quiet_start_input: Option<InputId>,
}

/// Result of draining tracked open turns at a clean Router stop.
///
/// Only the newest open turn per session is reported as cut off; any older open turns left in the
/// same session are returned in `stale_older_turns` for logging.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct RouterStopDrain {
    pub candidates: Vec<HelperTurnEndedCandidate>,
    pub stale_older_turns: Vec<(String, String)>,
}

/// Pure in-memory tracker of open helper turns and quiet-starting inputs (keep-warm and
/// accepted-outcomes-only).
///
/// Tracks every open turn (its start timestamp and whether it started quiet) so that:
/// 1. Normal ends and restart repair stamp the deterministic request id with the same start time.
/// 2. A clean Router stop emits `"was cut off because the Router stopped"` for only the newest
///    open non-quiet turn per session before `message_system.close()`.
/// 3. Quiet-started turns emit nothing unless a non-quiet `InputAccepted` joins the turn.
#[derive(Debug, Default)]
pub struct HelperTurnTracker {
    quiet_inputs: HashSet<InputId>,
    open_turns: BTreeMap<(String, String), OpenTurnState>,
    /// Sessions where a non-quiet turn just ended with `provider_started_next_turn` before
    /// the replacement turn's `TurnStarted` arrived, so that next turn must also be non-quiet.
    inherited_non_quiet_sessions: HashSet<String>,
    next_turn_seq: u64,
}

impl HelperTurnTracker {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register_quiet_input(&mut self, input_id: InputId) {
        self.quiet_inputs.insert(input_id);
    }

    pub fn forget_quiet_input(&mut self, input_id: &InputId) {
        self.quiet_inputs.remove(input_id);
    }

    /// Drains tracked open turns when the Router performs a clean stop: emits one `RouterStopped`
    /// candidate for only the newest open turn **that is not quiet** per session, and reports any
    /// older still-open non-quiet turns in that session as `stale_older_turns` for logging.
    #[must_use]
    pub fn drain_open_for_router_stop(&mut self) -> RouterStopDrain {
        let open = std::mem::take(&mut self.open_turns);
        self.inherited_non_quiet_sessions.clear();
        let mut by_session: BTreeMap<String, Vec<(String, OpenTurnState)>> = BTreeMap::new();
        for ((session_id, turn_id), state) in open {
            by_session
                .entry(session_id)
                .or_default()
                .push((turn_id, state));
        }
        let mut drain = RouterStopDrain::default();
        for (session_id, turns) in by_session {
            let mut non_quiet: Vec<(String, OpenTurnState)> = turns
                .into_iter()
                .filter(|(_, state)| state.quiet_start_input.is_none())
                .collect();
            non_quiet.sort_by_key(|(_, state)| state.seq);
            let Some((newest_turn_id, newest_state)) = non_quiet.pop() else {
                continue;
            };
            for (older_turn_id, _) in non_quiet {
                drain
                    .stale_older_turns
                    .push((session_id.clone(), older_turn_id));
            }
            drain.candidates.push(HelperTurnEndedCandidate {
                session_id,
                turn_id: newest_turn_id,
                outcome: HelperTurnOutcome::RouterStopped,
                started_at_ms: newest_state.started_at_ms,
            });
        }
        drain
    }

    #[must_use]
    pub fn observe(&mut self, fact: HelperTurnFact) -> Option<HelperTurnEndedCandidate> {
        match fact {
            HelperTurnFact::TurnStarted {
                session_id,
                turn_id,
                input_id,
                started_at_ms,
            } => {
                self.next_turn_seq = self.next_turn_seq.saturating_add(1);
                let seq = self.next_turn_seq;
                let consumed_quiet =
                    input_id.and_then(|id| self.quiet_inputs.remove(&id).then_some(id));
                let inherited_non_quiet = self.inherited_non_quiet_sessions.remove(&session_id);
                let quiet_start_input = if inherited_non_quiet {
                    None
                } else {
                    consumed_quiet
                };
                self.open_turns.insert(
                    (session_id, turn_id),
                    OpenTurnState {
                        seq,
                        started_at_ms,
                        quiet_start_input,
                    },
                );
                None
            }
            HelperTurnFact::InputAccepted {
                session_id,
                turn_id,
                input_id,
            } => {
                let joined_was_quiet = self.quiet_inputs.remove(&input_id);
                let key = (session_id, turn_id);
                if let Some(state) = self.open_turns.get_mut(&key)
                    && let Some(start_input) = &state.quiet_start_input
                    && !joined_was_quiet
                    && *start_input != input_id
                {
                    state.quiet_start_input = None;
                }
                None
            }
            HelperTurnFact::TurnEnded {
                session_id,
                turn_id,
                outcome,
                at_ms,
            }
            | HelperTurnFact::PreviousTurnEnded {
                session_id,
                turn_id,
                outcome,
                at_ms,
            } => {
                let open = self
                    .open_turns
                    .remove(&(session_id.clone(), turn_id.clone()));
                if open
                    .as_ref()
                    .is_some_and(|state| state.quiet_start_input.is_some())
                {
                    return None;
                }
                if is_superseded_by_next_turn(&outcome) {
                    // A non-quiet turn gave way to a next turn: ensure the replacement turn is
                    // also non-quiet regardless of which order TurnStarted/TurnEnded arrive.
                    let ended_seq = open.as_ref().map_or(0, |state| state.seq);
                    let mut promoted_existing = false;
                    for ((open_session, _), state) in &mut self.open_turns {
                        if open_session == &session_id && state.seq > ended_seq {
                            state.quiet_start_input = None;
                            promoted_existing = true;
                        }
                    }
                    if !promoted_existing {
                        self.inherited_non_quiet_sessions.insert(session_id);
                    }
                    return None;
                }
                let started_at_ms = open.map_or(at_ms, |state| state.started_at_ms);
                Some(HelperTurnEndedCandidate {
                    session_id,
                    turn_id,
                    outcome,
                    started_at_ms,
                })
            }
            HelperTurnFact::RestartInterrupted {
                session_id,
                turn_id,
                started_at_ms,
            } => {
                self.open_turns
                    .remove(&(session_id.clone(), turn_id.clone()));
                Some(HelperTurnEndedCandidate {
                    session_id,
                    turn_id,
                    outcome: HelperTurnOutcome::RouterStopped,
                    started_at_ms,
                })
            }
            HelperTurnFact::Replayed => None,
        }
    }
}

/// Decides whether to send, skip, or log an unreadable parent for one ended helper turn.
#[must_use]
pub fn decide_notice(
    candidate: &HelperTurnEndedCandidate,
    helper: &SessionRef,
    observe_target: &collaboration_protocol::SessionRef,
    parent: HelperParentLookup,
    title: Option<&str>,
) -> HelperNoticeDecision {
    if is_superseded_by_next_turn(&candidate.outcome) {
        return HelperNoticeDecision::Skip;
    }
    let parent = match parent {
        HelperParentLookup::Session(parent) => parent,
        HelperParentLookup::NoneOrPerson => return HelperNoticeDecision::Skip,
        HelperParentLookup::Unreadable(reason) => {
            return HelperNoticeDecision::LogUnreadableParent { reason };
        }
    };
    if parent == *helper {
        return HelperNoticeDecision::Skip;
    }
    let Some(request_id) =
        helper_turn_request_id(helper, &parent, &candidate.turn_id, candidate.started_at_ms)
    else {
        return HelperNoticeDecision::LogUnreadableParent {
            reason: "turn start timestamp out of UUIDv7 range".to_owned(),
        };
    };
    let Some(text) = format_helper_turn_notice(
        title,
        helper.session_id.as_str(),
        observe_target,
        &candidate.outcome,
    ) else {
        return HelperNoticeDecision::LogUnreadableParent {
            reason: "could not serialize helper observe target".to_owned(),
        };
    };
    let body = PostText::try_from(text).or_else(|_| {
        let fallback = format_helper_turn_notice(
            None,
            helper.session_id.as_str(),
            observe_target,
            &candidate.outcome,
        )
        .unwrap_or_default();
        PostText::try_from(fallback)
    });
    let Ok(body) = body else {
        return HelperNoticeDecision::LogUnreadableParent {
            reason: "rendered helper turn notice exceeded message bounds".to_owned(),
        };
    };
    HelperNoticeDecision::Send(HelperTurnNoticeWrite {
        helper: helper.clone(),
        parent,
        request_id,
        body,
    })
}

/// Deterministic UUIDv7 request id over `switchboard.helper-turn-ended.v1`, helper, parent,
/// and turn id, stamped with `started_at_ms` (the turn's start time). No generation is included.
#[must_use]
pub fn helper_turn_request_id(
    helper: &SessionRef,
    parent: &SessionRef,
    turn_id: &str,
    started_at_ms: i64,
) -> Option<RequestId> {
    let mut hash = Sha512::new();
    hash.update(REQUEST_ID_DOMAIN);
    for address in [helper, parent] {
        hash.update(address.machine_id.as_str().as_bytes());
        let session = address.session_id.as_str().as_bytes();
        hash.update(u64::try_from(session.len()).ok()?.to_be_bytes());
        hash.update(session);
    }
    let turn = turn_id.as_bytes();
    hash.update(u64::try_from(turn.len()).ok()?.to_be_bytes());
    hash.update(turn);
    let stamp = u64::try_from(started_at_ms).ok()?;
    let digest = hash.finalize();
    let mut bytes = [0_u8; 10];
    bytes.copy_from_slice(digest.first_chunk::<10>()?);
    uuid::Builder::from_unix_timestamp_millis(stamp, &bytes)
        .into_uuid()
        .to_string()
        .parse()
        .ok()
}

/// How a Lead can follow up after a helper's turn ends (`CHANGE-6.md` §1).
///
/// Decided by type from the helper's endpoint program and the turn-end kind — never by searching
/// rendered text:
/// - `HelperTurnOutcome::RouterStopped` (any program): the notice arrives after a Router restart
///   when in-memory provider history is empty, so `events_observe` would return no helper words.
/// - Provider helper (`ClaudeCode`, `Cursor`, `Antigravity`) whose turn ended in this Router run:
///   in-memory provider history holds the helper's words, so `events_observe` with Serde `target`
///   JSON works.
/// - Codex (or any non-provider endpoint) whose turn ended in this Router run: `events_observe`
///   resumes the thread and discards the resume response, returning only future events.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum HelperNoticeFollowUp {
    ObserveWithTarget,
    AskWithNextPrompt,
    ContinueAfterRouterStop,
}

fn notice_follow_up(
    observe_target: &collaboration_protocol::SessionRef,
    outcome: &HelperTurnOutcome,
) -> HelperNoticeFollowUp {
    if matches!(outcome, HelperTurnOutcome::RouterStopped) {
        return HelperNoticeFollowUp::ContinueAfterRouterStop;
    }
    let endpoint_id = String::from(observe_target.endpoint.endpoint_id.clone());
    if collaboration_protocol::ProviderKind::from_canonical_endpoint_id(&endpoint_id).is_some() {
        HelperNoticeFollowUp::ObserveWithTarget
    } else {
        HelperNoticeFollowUp::AskWithNextPrompt
    }
}

/// Exact single-paragraph wording for a helper turn-ended notice (`CHANGE-5.md` §1, `CHANGE-6.md` §1).
///
/// Names `events_observe` with Serde `target` JSON only for provider helpers (`claude-local`,
/// `cursor-local`, `antigravity-local`) whose turn ended in this Router run (omitting the extra
/// `(session <id>)` in prose when `helper_session_id` matches `observe_target.session_id`).
/// Without the target JSON (Codex helpers and any Router-stop/restart cut-off notice), the helper
/// session id always stands in the text.
#[must_use]
pub fn format_helper_turn_notice(
    title: Option<&str>,
    helper_session_id: &str,
    observe_target: &collaboration_protocol::SessionRef,
    outcome: &HelperTurnOutcome,
) -> Option<String> {
    let phrase = outcome_phrase(outcome);
    let cleaned_title = title.and_then(clean_inline_title);
    match notice_follow_up(observe_target, outcome) {
        HelperNoticeFollowUp::ObserveWithTarget => {
            let target_json = serde_json::to_string(observe_target).ok()?;
            let target_session_id = String::from(observe_target.session_id.clone());
            let extra_session =
                (helper_session_id != target_session_id).then_some(helper_session_id);
            let subject = format_subject(cleaned_title, extra_session);
            Some(format!(
                "Router notice: {subject} {phrase}. Read what it said with events_observe, target {target_json}, or send it the next prompt."
            ))
        }
        HelperNoticeFollowUp::AskWithNextPrompt => {
            let subject = format_subject(cleaned_title, Some(helper_session_id));
            Some(format!(
                "Router notice: {subject} {phrase}. Ask it for its result with the next prompt; load it first if it is not loaded."
            ))
        }
        HelperNoticeFollowUp::ContinueAfterRouterStop => {
            let subject = format_subject(cleaned_title, Some(helper_session_id));
            Some(format!(
                "Router notice: {subject} {phrase}. To go on, load it if it is not loaded, and send it the next prompt."
            ))
        }
    }
}

fn format_subject(cleaned_title: Option<String>, session_id: Option<&str>) -> String {
    match (cleaned_title, session_id) {
        (Some(title), Some(id)) => format!("your helper \"{title}\" (session {id})"),
        (Some(title), None) => format!("your helper \"{title}\""),
        (None, Some(id)) => format!("your helper (session {id})"),
        (None, None) => "your helper".to_owned(),
    }
}

/// Human phrase for each turn end outcome (`DESIGN-2.md` §9, `CHANGE-1.md` §2).
#[must_use]
pub fn outcome_phrase(outcome: &HelperTurnOutcome) -> Cow<'static, str> {
    match outcome {
        HelperTurnOutcome::Ended {
            local_cause: Some(LocalCause::OutputOverflow),
            ..
        } => Cow::Borrowed("stopped at a limit"),
        HelperTurnOutcome::Ended {
            stop_reason: StopReason::EndTurn,
            ..
        } => Cow::Borrowed("finished its turn"),
        HelperTurnOutcome::Ended {
            stop_reason: StopReason::Cancelled,
            ..
        } => Cow::Borrowed("was stopped"),
        HelperTurnOutcome::Ended {
            stop_reason: StopReason::Refusal,
            ..
        } => Cow::Borrowed("refused to go on"),
        HelperTurnOutcome::Ended {
            stop_reason: StopReason::MaxTokens | StopReason::MaxTurnRequests,
            ..
        } => Cow::Borrowed("stopped at a limit"),
        HelperTurnOutcome::Ended {
            stop_reason: StopReason::Unknown(code),
            ..
        } if code == StopReason::PROVIDER_IDLE => Cow::Borrowed("finished its turn"),
        HelperTurnOutcome::Ended {
            stop_reason: StopReason::Unknown(code),
            ..
        } => Cow::Owned(format!(
            "ended its turn, for a reason the Router does not know: \"{code}\""
        )),
        HelperTurnOutcome::Lost { reason } => match reason {
            TurnLostReason::ProviderRetired => Cow::Borrowed("lost its turn: its program ended"),
            TurnLostReason::ProviderTurnFailed => {
                Cow::Borrowed("lost its turn: its program reported a failure")
            }
            TurnLostReason::EndNotObservable => {
                Cow::Borrowed("lost its turn: the Router could not see how it ended")
            }
        },
        HelperTurnOutcome::ApprovalUnavailable => Cow::Borrowed(
            "ended its turn: it needed an answer or an approval that nobody could give",
        ),
        HelperTurnOutcome::RouterStopped => Cow::Borrowed("was cut off because the Router stopped"),
    }
}

fn is_superseded_by_next_turn(outcome: &HelperTurnOutcome) -> bool {
    matches!(
        outcome,
        HelperTurnOutcome::Ended {
            stop_reason: StopReason::Unknown(code),
            ..
        } if code == StopReason::PROVIDER_STARTED_NEXT_TURN
    )
}

fn clean_inline_title(raw: &str) -> Option<String> {
    let single_line: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    (!single_line.is_empty()).then_some(single_line)
}

#[cfg(test)]
#[path = "turn_notice_decision_test.rs"]
mod tests;
