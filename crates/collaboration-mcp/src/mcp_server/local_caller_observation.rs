//! Compare the program's chat with the live answer. This path only emits diagnostics.
#[cfg(test)]
#[path = "local_caller_observation_test.rs"]
mod tests;

use super::{
    CollaborationMcpServer,
    named_caller::{CallerArgument, UnprovenToolHandling, unproven_tool_handling},
};
use crate::collaboration_api_router::local_callers::{
    LONGEST_LOOK, LocalConnection, LocalListener, LookStarted,
};
use crate::{LocalPeerObserver, ObservedAncestor, ObservedConnection};
use axum::extract::ConnectInfo;
use collaboration_contracts::{McpAuthenticatedCaller, SessionMcpTokenAuthenticator};
use collaboration_protocol::SessionId;
use rmcp::{
    model::CallToolRequestParams,
    service::{RequestContext, RoleServer},
};
use serde_json::{Map, Value};
use switchboard_harness_baseline::{
    ClaudeRunSessionClaim, KnownInteractiveProgram as Program, ObservedProcessSignature,
    ObservedRunKey, OldCallerAnswer, ShadowEvidence, ShadowRefusalReason as Why, ShadowVerdict,
    classify_program_signature, disagrees_with_old_answer, evaluate_shadow_verdict,
    extract_antigravity_chat_ids, extract_codex_chat_id, nested_agent_ancestor,
};

#[derive(Default)]
struct ChatObservation {
    source: &'static str,
    chat: Option<String>,
    root: Option<String>,
    conversation: Option<String>,
    conflicts: Vec<i32>,
    other_live_runs_seen: Vec<i32>,
    admitted: Option<String>,
}

impl ChatObservation {
    async fn read(
        program: Program,
        run: ObservedRunKey,
        observer: &dyn LocalPeerObserver,
        meta: &Map<String, Value>,
    ) -> Self {
        match program {
            Program::Codex => Self {
                source: "codex_meta_thread_id",
                chat: extract_codex_chat_id(meta),
                ..Self::default()
            },
            Program::Antigravity => {
                let ids = extract_antigravity_chat_ids(meta);
                Self {
                    source: ids.source(),
                    chat: ids.effective_chat_id().map(str::to_owned),
                    root: ids.root_conversation_id,
                    conversation: ids.conversation_id,
                    ..Self::default()
                }
            }
            Program::Claude => {
                let claim = observer.lookup_claude_session(run).await;
                let chat = claim.matched_chat().map(str::to_owned);
                let mut conflicts = Vec::new();
                let source = match claim {
                    ClaudeRunSessionClaim::Matched {
                        conflicting_live_pids,
                        ..
                    } => {
                        conflicts = conflicting_live_pids;
                        "claude_session_file"
                    }
                    ClaudeRunSessionClaim::StaleStartTime { .. } => {
                        "claude_session_stale_start_time"
                    }
                    ClaudeRunSessionClaim::MissingProcStart { .. } => {
                        "claude_session_missing_proc_start"
                    }
                    ClaudeRunSessionClaim::PidMismatch => "claude_session_pid_mismatch",
                    ClaudeRunSessionClaim::NotFound => "claude_session_file_missing",
                    ClaudeRunSessionClaim::Unreadable => "claude_session_file_unreadable",
                };
                Self {
                    source,
                    chat,
                    conflicts,
                    ..Self::default()
                }
            }
            Program::CursorApp | Program::CursorNode => Self {
                source: "per_run",
                ..Self::default()
            },
        }
    }
}

#[derive(Default)]
struct Observation {
    signature: Option<ObservedProcessSignature>,
    cache_hit: bool,
    program: Option<Program>,
    identity: ChatObservation,
}

impl Observation {
    async fn collect(
        &mut self,
        local: &LocalListener,
        observer: &dyn LocalPeerObserver,
        peer: &ObservedConnection,
        meta: &Map<String, Value>,
        admission: Option<&dyn SessionMcpTokenAuthenticator>,
        claimed: Option<&str>,
    ) -> Result<ShadowVerdict, Why> {
        let run = peer.run.ok_or_else(|| Why::ConnectionHolderUnknown {
            detail: peer
                .lookup_error
                .clone()
                .unwrap_or_else(|| "no process".into()),
        })?;
        let (signature, hit) = local
            .callers
            .signature(observer, run)
            .await
            .map_err(|detail| Why::SignatureUnavailable { detail })?;
        let classification = classify_program_signature(&signature);
        self.signature = Some(signature);
        self.cache_hit = hit;
        self.program = classification.program();
        if let Some(program) = self.program {
            self.identity = ChatObservation::read(program, run, observer, meta).await;
            if let Some(chat) = self.identity.chat.as_deref() {
                // Only Claude's current session files can establish competing claims.
                if matches!(program, Program::Codex | Program::Antigravity) {
                    self.identity.other_live_runs_seen = local
                        .callers
                        .other_live_runs_seen(observer, run, program.as_str(), chat)
                        .await;
                }
                self.identity.admitted = SessionId::try_from(chat.to_owned())
                    .ok()
                    .and_then(|id| admission?.admitted_interactive_session(&id))
                    .map(|session| session.session_id.into());
            }
        }
        let programs: Vec<_> = peer
            .ancestry
            .iter()
            .map(ObservedAncestor::running)
            .collect();
        Ok(evaluate_shadow_verdict(&ShadowEvidence {
            classification: Ok(&classification),
            nested: nested_agent_ancestor(&programs),
            chat_id: self.identity.chat.as_deref(),
            missing_reason: self.identity.source,
            conflicts: &self.identity.conflicts,
            admitted: self.identity.admitted.as_deref(),
            claimed,
        }))
    }
}

pub(super) async fn observe_bearerless_tool_call(
    server: &CollaborationMcpServer,
    context: &RequestContext<RoleServer>,
    request: &CallToolRequestParams,
    caller_arg: Option<CallerArgument>,
    authenticated: &McpAuthenticatedCaller,
) {
    let Some(parts) = context.extensions.get::<http::request::Parts>() else {
        return;
    };
    let (Some(ConnectInfo(connection)), Some(local), Some(LookStarted(started))) = (
        parts.extensions.get::<ConnectInfo<LocalConnection>>(),
        parts.extensions.get::<LocalListener>(),
        parts.extensions.get::<LookStarted>(),
    ) else {
        return;
    };
    let Some(observer) = local.callers.observer() else {
        return;
    };
    let clock = local.callers.clock.as_ref();
    let old = match authenticated {
        McpAuthenticatedCaller::Session(chat) => OldCallerAnswer::BelievedAdmittedChat {
            session_id: chat.session_id.clone().into(),
        },
        McpAuthenticatedCaller::Unproven => {
            match unproven_tool_handling(server.surface.endpoint, request.name.as_ref()) {
                UnprovenToolHandling::Allowed => OldCallerAnswer::UnprovenToolAllowed,
                UnprovenToolHandling::DecidedByTool => OldCallerAnswer::UnprovenDecidedByTool,
                UnprovenToolHandling::Refused => OldCallerAnswer::UnprovenWillBeRefused,
            }
        }
    };
    let claimed: Option<String> = caller_arg
        .and_then(|arg| arg.claimed_session(request.arguments.as_ref()?))
        .map(Into::into);
    // The middleware populated the cell before dispatch. Charge its wait to this request too.
    let peer = connection.observed(local).await;
    let mut observation = Observation::default();
    let remaining =
        LONGEST_LOOK.saturating_sub(clock.monotonic_now().saturating_duration_since(*started));
    let result = if remaining.is_zero() {
        None
    } else {
        let collect = observation.collect(
            local,
            observer,
            peer,
            &context.meta,
            server.mcp_token_authenticator.as_deref(),
            claimed.as_deref(),
        );
        tokio::select! {
            () = local.shutdown.cancelled() => None,
            finished = router_clock::timeout(clock, remaining, collect) => finished.ok(),
        }
    };
    let verdict = match result {
        Some(Ok(verdict)) => verdict,
        Some(Err(reason)) => ShadowVerdict::WouldRefuse(reason),
        None => ShadowVerdict::WouldRefuse(Why::ObservationTimedOut {
            detail: "observation cancelled or timed out".into(),
        }),
    };
    let elapsed = clock.monotonic_now().saturating_duration_since(*started);
    let (old_answer_kind, old_session_id) = match &old {
        OldCallerAnswer::BelievedAdmittedChat { session_id } => {
            ("BelievedAdmittedChat", Some(session_id.as_str()))
        }
        OldCallerAnswer::UnprovenToolAllowed => ("UnprovenToolAllowed", None),
        OldCallerAnswer::UnprovenDecidedByTool => ("UnprovenDecidedByTool", None),
        OldCallerAnswer::UnprovenWillBeRefused => ("UnprovenWillBeRefused", None),
    };
    let (shadow_verdict, shadow_refusal_reason) = match &verdict {
        ShadowVerdict::WouldAllow { .. } => ("WouldAllow", None),
        ShadowVerdict::WouldRequirePerRunApproval { rights_note, .. } => (
            "WouldRequirePerRunApproval",
            Some((*rights_note).to_owned()),
        ),
        ShadowVerdict::WouldRefuse(reason) => ("WouldRefuse", Some(format!("{reason:?}"))),
    };
    let signature = observation.signature.as_ref();
    let identity = &observation.identity;
    let ancestry = peer
        .ancestry
        .iter()
        .map(|p| format!("{}({})", p.name, p.process))
        .collect::<Vec<_>>()
        .join(" < ");
    let proxy_headers_present = [
        "forwarded",
        "x-forwarded-for",
        "x-forwarded-host",
        "x-forwarded-proto",
        "via",
        "x-real-ip",
    ]
    .iter()
    .any(|key| parts.headers.contains_key(*key));
    let user_agent = parts
        .headers
        .get(http::header::USER_AGENT)
        .and_then(|v| v.to_str().ok());
    tracing::info!(
        target: "local_caller_observation",
        endpoint = server.surface.endpoint.path(),
        tool = logged_tool_name(request.name.as_ref()),
        user_agent,
        proxy_headers_present,
        old_answer_kind,
        old_session_id,
        claimed_session_id = claimed.as_deref(),
        caller_pid = peer.run.map(|r| r.process),
        caller_started_secs = peer.run.map(|r| r.started_seconds),
        caller_started_microseconds = peer.run.map(|r| r.started_microseconds),
        caller_name = peer.ancestry.first().map(|p| p.name.as_str()),
        caller_program = observation.program.map(Program::as_str),
        signature_category = signature.map(|s| format!("{:?}", s.category)),
        signature_team_id = signature.and_then(|s| s.team_id.as_deref()),
        signature_identifier = signature.and_then(|s| s.identifier.as_deref()),
        signature_cdhash = signature.and_then(|s| s.cdhash_hex.as_deref()),
        signature_status_flags = signature.map(|s| s.status_flags),
        signature_cache_hit = observation.cache_hit,
        lookup_elapsed_ms = u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX),
        ancestry,
        reaches_the_top = peer.reaches_the_top,
        chat_source = identity.source,
        observed_chat_id = identity.chat.as_deref(),
        observed_root_chat_id = identity.root.as_deref(),
        observed_conversation_id = identity.conversation.as_deref(),
        admitted_session_id = identity.admitted.as_deref(),
        conflicting_live_pids = ?identity.conflicts,
        other_live_runs_seen_for_chat = ?identity.other_live_runs_seen,
        shadow_verdict,
        shadow_refusal_reason,
        disagreement = disagrees_with_old_answer(&old, &verdict),
    );
}

fn logged_tool_name(name: &str) -> &str {
    const MAX_TOOL_BYTES: usize = 128;
    name.split_at(name.floor_char_boundary(MAX_TOOL_BYTES)).0
}
