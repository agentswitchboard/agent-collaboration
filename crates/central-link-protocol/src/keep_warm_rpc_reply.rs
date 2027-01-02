//! Strict correlation of a keep-warm reply with the request it answers: the
//! Mac accepts an answer only when it is the kind the request asked for and
//! every echoed fact matches (scope, harness, model, policy, session, ordering,
//! and the session-toggle cap).
use super::{
    CentralSessionId, EffectiveKeepWarmView, HarnessKind, KEEP_WARM_DEFAULT_PAGE_SIZE,
    KEEP_WARM_PAGE_MAX, KeepWarmAnswer, KeepWarmCallRequest, KeepWarmCommandReply,
    KeepWarmModelWire, KeepWarmOperation, KeepWarmOverrideKeyWire, KeepWarmPolicyWire,
    KeepWarmResult, KeepWarmScopeWire, KeepWarmSourceWire, OrganizationId,
};
use fleet_rpc::{CorrelatedRpc, Rpc};

/// Request facts remembered so the reply is accepted only when it correlates strictly.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum KeepWarmReplyContext {
    Set {
        scope: KeepWarmScopeWire,
        harness: HarnessKind,
        model: Option<KeepWarmModelWire>,
        policy: KeepWarmPolicyWire,
    },
    Clear,
    List {
        after: Option<KeepWarmOverrideKeyWire>,
        limit: usize,
    },
    ResolveEffective {
        session_id: CentralSessionId,
        model: Option<KeepWarmModelWire>,
    },
    SessionToggle {
        session_id: CentralSessionId,
        enabled: bool,
        model: Option<KeepWarmModelWire>,
    },
}

/// A keep-warm reply did not match the correlated request it claimed to answer.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
#[error("keep-warm reply did not match the correlated request")]
pub struct KeepWarmReplyMismatch;

fn is_canonical_uuid_v7(value: &str) -> bool {
    uuid::Uuid::parse_str(value).is_ok_and(|id| {
        id.get_version() == Some(uuid::Version::SortRand)
            && id.get_variant() == uuid::Variant::RFC4122
            && id.hyphenated().to_string() == value
    })
}

/// Correlated RPC for prompt-cache keep-warm commands on the machine link.
pub struct KeepWarmCommandRpc;

impl Rpc for KeepWarmCommandRpc {
    type Target = OrganizationId;
    type Request = KeepWarmCallRequest;
    type Reply = KeepWarmCommandReply;
}

impl CorrelatedRpc for KeepWarmCommandRpc {
    type ReplyContext = KeepWarmReplyContext;
    type CheckedReply = KeepWarmCommandReply;
    type InvalidReply = KeepWarmReplyMismatch;

    fn reply_context(request: &Self::Request) -> Self::ReplyContext {
        match request {
            KeepWarmCallRequest::Session {
                session_id,
                operation,
                ..
            } => match operation {
                KeepWarmOperation::Set {
                    scope,
                    harness,
                    model,
                    policy,
                } => KeepWarmReplyContext::Set {
                    scope: scope.clone(),
                    harness: harness.clone(),
                    model: model.clone(),
                    policy: *policy,
                },
                KeepWarmOperation::Clear { .. } => KeepWarmReplyContext::Clear,
                KeepWarmOperation::List { after, limit } => KeepWarmReplyContext::List {
                    after: after.clone(),
                    limit: usize::from(limit.unwrap_or(KEEP_WARM_DEFAULT_PAGE_SIZE)),
                },
                KeepWarmOperation::ResolveEffective {
                    session_id: resolved,
                    model,
                } => KeepWarmReplyContext::ResolveEffective {
                    session_id: resolved.clone(),
                    model: model.clone(),
                },
                KeepWarmOperation::SetSessionToggle { enabled, model } => {
                    KeepWarmReplyContext::SessionToggle {
                        session_id: session_id.clone(),
                        enabled: *enabled,
                        model: model.clone(),
                    }
                }
            },
            KeepWarmCallRequest::ResolveForRegisteredSession { session_id, model } => {
                KeepWarmReplyContext::ResolveEffective {
                    session_id: session_id.clone(),
                    model: model.clone(),
                }
            }
        }
    }

    fn check_reply(
        context: Self::ReplyContext,
        reply: Self::Reply,
    ) -> Result<Self::CheckedReply, Self::InvalidReply> {
        let KeepWarmResult::Answered { ref answer } = reply.result else {
            return Ok(reply);
        };
        let matched = match (context, answer) {
            (
                KeepWarmReplyContext::Set {
                    scope,
                    harness,
                    model,
                    policy,
                },
                KeepWarmAnswer::Set { override_row },
            ) => {
                is_canonical_uuid_v7(&override_row.override_id)
                    && override_row.scope == scope
                    && override_row.harness == harness
                    && override_row.model == model
                    && override_row.policy == policy
                    && override_row.policy.cadence_valid()
            }
            (KeepWarmReplyContext::Clear, KeepWarmAnswer::Cleared { .. }) => true,
            (
                KeepWarmReplyContext::List { after, limit },
                KeepWarmAnswer::Listed { overrides, next },
            ) => {
                let within_limit =
                    overrides.len() <= limit && limit <= usize::from(KEEP_WARM_PAGE_MAX);
                let mut previous: Option<KeepWarmOverrideKeyWire> = after;
                let rows_valid = overrides.iter().all(|row| {
                    let current = row.key();
                    let strictly_after = previous
                        .as_ref()
                        .is_none_or(|prev| current.sort_key() > prev.sort_key());
                    previous = Some(current);
                    strictly_after
                        && is_canonical_uuid_v7(&row.override_id)
                        && row.policy.cadence_valid()
                        && model_at_broader_scope(&row.scope, row.model.as_ref())
                });
                let cursor_valid = match next {
                    None => true,
                    Some(cursor) => {
                        overrides.len() == limit
                            && overrides.last().is_some_and(|last| last.key() == *cursor)
                    }
                };
                within_limit && rows_valid && cursor_valid
            }
            (
                KeepWarmReplyContext::ResolveEffective { session_id, model },
                KeepWarmAnswer::Effective { effective },
            ) => effective_matches(effective, &session_id, model.as_ref()),
            (
                KeepWarmReplyContext::SessionToggle {
                    session_id,
                    enabled,
                    model,
                },
                KeepWarmAnswer::SessionToggle {
                    session_id: answered,
                    enabled: stored,
                    effective,
                },
            ) => {
                *answered == session_id
                    && *stored == enabled
                    && effective.session_toggle_enabled == enabled
                    && effective_matches(effective, &session_id, model.as_ref())
            }
            (
                KeepWarmReplyContext::Set { .. }
                | KeepWarmReplyContext::Clear
                | KeepWarmReplyContext::List { .. }
                | KeepWarmReplyContext::ResolveEffective { .. }
                | KeepWarmReplyContext::SessionToggle { .. },
                KeepWarmAnswer::Set { .. }
                | KeepWarmAnswer::Cleared { .. }
                | KeepWarmAnswer::Listed { .. }
                | KeepWarmAnswer::Effective { .. }
                | KeepWarmAnswer::SessionToggle { .. },
            ) => false,
        };
        if matched {
            Ok(reply)
        } else {
            Err(KeepWarmReplyMismatch)
        }
    }

    fn into_wire(checked: Self::CheckedReply) -> Self::Reply {
        checked
    }
}

/// A model-specific override exists only at the organization, a workspace or
/// a machine.
fn model_at_broader_scope(scope: &KeepWarmScopeWire, model: Option<&KeepWarmModelWire>) -> bool {
    model.is_none() || !matches!(scope, KeepWarmScopeWire::Session { .. })
}

/// The effective answer is for the asked session and model, its source is
/// one of that subject's own scopes (and model), and the session's toggle
/// caps it: a session turned off is always disabled, and a toggle-off source
/// appears only then, carrying a valid inherited cadence.
fn effective_matches(
    effective: &EffectiveKeepWarmView,
    session_id: &CentralSessionId,
    model: Option<&KeepWarmModelWire>,
) -> bool {
    let subject = &effective.subject;
    let source_valid = match &effective.source {
        KeepWarmSourceWire::CompiledDefault {} => true,
        KeepWarmSourceWire::LegacyToggleOff { .. } => false,
        KeepWarmSourceWire::Override {
            scope,
            override_id,
            model: source_model,
        } => {
            let scope_matches = match scope {
                KeepWarmScopeWire::Org { id } => *id == subject.organization_id,
                KeepWarmScopeWire::Workspace { id } => *id == subject.workspace_id,
                KeepWarmScopeWire::Machine { id } => *id == subject.machine_id,
                KeepWarmScopeWire::Session { id } => id == session_id,
            };
            scope_matches
                && is_canonical_uuid_v7(override_id)
                && model_at_broader_scope(scope, source_model.as_ref())
                && source_model
                    .as_ref()
                    .is_none_or(|named| subject.model.as_ref() == Some(named))
        }
        KeepWarmSourceWire::SessionToggleOff {
            inherited_every_minutes,
            inherited_max_pings,
        } => {
            !effective.session_toggle_enabled
                && KeepWarmPolicyWire::Enabled {
                    every_minutes: *inherited_every_minutes,
                    max_pings: *inherited_max_pings,
                }
                .cadence_valid()
        }
    };
    let toggle_capped =
        effective.session_toggle_enabled || effective.policy == KeepWarmPolicyWire::Disabled {};
    subject.session_id == *session_id
        && subject.model.as_ref() == model
        && source_valid
        && toggle_capped
        && effective.policy.cadence_valid()
}
