#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Dual-host Central prompt-cache keep-warm RPC conformance scenarios.
//!
//! Both Tokio and Cloudflare Workerd run these exact journeys over the real
//! authenticated machine link to verify caller session proof enforcement,
//! authoritative `actor_machine_sessions` subject derivation, scope membership
//! checks, precedence, clear reversion, keyset pagination, and org isolation.
use crate::{
    ConformanceResult as Result,
    approval_link_scenarios::{ApprovalLinkFixture, heartbeat},
    session_link_scenarios::{SESSION_WORKSPACE, answer, call, register_session},
};
use central_link_protocol::{
    LinkCallRefusal, TypedCallResult,
    keep_warm_rpc::{
        CentralSessionId, EffectiveKeepWarmView, HarnessKind, KeepWarmAnswer, KeepWarmCallRequest,
        KeepWarmCommandRpc, KeepWarmOperation, KeepWarmOverrideKeyWire, KeepWarmPolicyWire,
        KeepWarmRefusalCode, KeepWarmResult, KeepWarmScopeWire, KeepWarmSourceWire, OrganizationId,
        SessionSecret, WorkspaceId,
    },
};
use reqwest_websocket::{CloseCode, WebSocket};

const CLAUDE_AGENT: &str = "d99-keep-warm-claude";
const FOREIGN_ORG: &str = "019f0000-0000-7000-8000-00000000d99f";
const UNKNOWN_WORKSPACE: &str = "019f0000-0000-7000-8000-00000000d99a";
const UNKNOWN_SESSION: &str = "019f0000-0000-7000-8000-00000000d99b";

async fn send_keep_warm_request(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    request: KeepWarmCallRequest,
) -> Result<KeepWarmResult> {
    let reply = call::<KeepWarmCommandRpc>(socket, organization, request).await?;
    Ok(answer::<KeepWarmCommandRpc>(reply, organization)?.result)
}

async fn send_session_op(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    caller_session: &CentralSessionId,
    secret: &SessionSecret,
    operation: KeepWarmOperation,
) -> Result<KeepWarmResult> {
    send_keep_warm_request(
        socket,
        organization,
        KeepWarmCallRequest::Session {
            session_id: caller_session.clone(),
            secret: secret.clone(),
            operation,
        },
    )
    .await
}

async fn expect_session_answer(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    caller_session: &CentralSessionId,
    secret: &SessionSecret,
    operation: KeepWarmOperation,
) -> Result<KeepWarmAnswer> {
    match send_session_op(socket, organization, caller_session, secret, operation).await? {
        KeepWarmResult::Answered { answer } => Ok(answer),
        KeepWarmResult::Refused { code, message } => {
            Err(format!("unexpected keep-warm refusal {code:?}: {message}").into())
        }
    }
}

async fn resolve_effective_as_session(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    caller_session: &CentralSessionId,
    secret: &SessionSecret,
    session_id: &CentralSessionId,
) -> Result<EffectiveKeepWarmView> {
    match expect_session_answer(
        socket,
        organization,
        caller_session,
        secret,
        KeepWarmOperation::ResolveEffective {
            session_id: session_id.clone(),
            model: None,
        },
    )
    .await?
    {
        KeepWarmAnswer::Effective { effective } => Ok(effective),
        other @ (KeepWarmAnswer::Set { .. }
        | KeepWarmAnswer::Cleared { .. }
        | KeepWarmAnswer::Listed { .. }
        | KeepWarmAnswer::SessionToggle { .. }) => {
            Err(format!("expected Effective answer, got {other:?}").into())
        }
    }
}

async fn resolve_effective_as_runtime(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    session_id: &CentralSessionId,
) -> Result<EffectiveKeepWarmView> {
    match send_keep_warm_request(
        socket,
        organization,
        KeepWarmCallRequest::ResolveForRegisteredSession {
            session_id: session_id.clone(),
            model: None,
        },
    )
    .await?
    {
        KeepWarmResult::Answered {
            answer: KeepWarmAnswer::Effective { effective },
        } => Ok(effective),
        other @ (KeepWarmResult::Answered {
            answer:
                KeepWarmAnswer::Set { .. }
                | KeepWarmAnswer::Cleared { .. }
                | KeepWarmAnswer::Listed { .. }
                | KeepWarmAnswer::SessionToggle { .. },
        }
        | KeepWarmResult::Refused { .. }) => {
            Err(format!("expected runtime Effective answer, got {other:?}").into())
        }
    }
}

/// Proves precedence (`session > machine > workspace > org > compiled default`),
/// clear reversion across every scope, idempotent repeat clears, and runtime
/// read-only effective derivation from `actor_machine_sessions`.
pub async fn keep_warm_precedence_and_clear_reversion(
    fixture: &impl ApprovalLinkFixture,
) -> Result<()> {
    let target = fixture.target()?;
    let mut socket = fixture
        .connect_with_reader(Some(central_link_protocol::MacVocabulary::CURRENT))
        .await?;
    let (central_session_id, secret) =
        register_session(&mut socket, &target.organization_id, CLAUDE_AGENT).await?;
    let workspace_id: WorkspaceId = SESSION_WORKSPACE.parse()?;

    // 1. Compiled provider default with zero overrides (register_session registers codex;
    //    check BOTH session caller and RouterRuntime resolve paths return the exact same policy).
    let session_default = resolve_effective_as_session(
        &mut socket,
        &target.organization_id,
        &central_session_id,
        &secret,
        &central_session_id,
    )
    .await?;
    let runtime_default =
        resolve_effective_as_runtime(&mut socket, &target.organization_id, &central_session_id)
            .await?;
    assert_eq!(session_default, runtime_default);
    assert_eq!(
        session_default.source,
        KeepWarmSourceWire::CompiledDefault {}
    );

    // Determine the registered session's harness from its compiled default
    // (Codex/Cursor -> Disabled, Claude -> Enabled(55, 3)).
    let registered_harness = match session_default.policy {
        KeepWarmPolicyWire::Enabled { .. } | KeepWarmPolicyWire::LegacyEnabled { .. } => {
            HarnessKind::Claude
        }
        KeepWarmPolicyWire::Disabled {} => HarnessKind::Codex,
    };

    // 2. Stack overrides from broadest to narrowest: org -> workspace -> machine -> session.
    let org_scope = KeepWarmScopeWire::Org {
        id: target.organization_id.clone(),
    };
    let workspace_scope = KeepWarmScopeWire::Workspace { id: workspace_id };
    let machine_scope = KeepWarmScopeWire::Machine {
        id: target.machine_id.clone(),
    };
    let session_scope = KeepWarmScopeWire::Session {
        id: central_session_id.clone(),
    };

    let org_policy = KeepWarmPolicyWire::Enabled {
        every_minutes: 40,
        max_pings: 6,
    };
    let workspace_policy = KeepWarmPolicyWire::Enabled {
        every_minutes: 30,
        max_pings: 4,
    };
    let machine_policy = KeepWarmPolicyWire::Enabled {
        every_minutes: 20,
        max_pings: 3,
    };
    let session_policy = KeepWarmPolicyWire::Disabled {};

    for (scope, policy) in [
        (org_scope.clone(), org_policy),
        (workspace_scope.clone(), workspace_policy),
        (machine_scope.clone(), machine_policy),
        (session_scope.clone(), session_policy),
    ] {
        let KeepWarmAnswer::Set { override_row } = expect_session_answer(
            &mut socket,
            &target.organization_id,
            &central_session_id,
            &secret,
            KeepWarmOperation::Set {
                scope: scope.clone(),
                harness: registered_harness.clone(),
                model: None,
                policy,
            },
        )
        .await?
        else {
            return Err("expected Set answer".into());
        };
        assert_eq!(override_row.scope, scope);
        assert_eq!(override_row.harness, registered_harness);
        assert_eq!(override_row.policy, policy);

        let effective =
            resolve_effective_as_runtime(&mut socket, &target.organization_id, &central_session_id)
                .await?;
        assert_eq!(effective.policy, policy);
        assert_eq!(
            effective.source,
            KeepWarmSourceWire::Override {
                scope,
                override_id: override_row.override_id,
                model: None,
            }
        );
    }

    // 3. Clear from narrowest back to broadest, verifying exact reversion at every layer.
    let KeepWarmAnswer::Cleared { cleared } = expect_session_answer(
        &mut socket,
        &target.organization_id,
        &central_session_id,
        &secret,
        KeepWarmOperation::Clear {
            scope: session_scope.clone(),
            harness: registered_harness.clone(),
            model: None,
        },
    )
    .await?
    else {
        return Err("expected Cleared answer".into());
    };
    assert!(cleared);
    // Repeat clear is idempotent.
    let KeepWarmAnswer::Cleared { cleared: again } = expect_session_answer(
        &mut socket,
        &target.organization_id,
        &central_session_id,
        &secret,
        KeepWarmOperation::Clear {
            scope: session_scope,
            harness: registered_harness.clone(),
            model: None,
        },
    )
    .await?
    else {
        return Err("expected second Cleared answer".into());
    };
    assert!(!again);

    let after_session_clear =
        resolve_effective_as_runtime(&mut socket, &target.organization_id, &central_session_id)
            .await?;
    assert_eq!(after_session_clear.policy, machine_policy);

    for (scope, expected_policy) in [
        (machine_scope, workspace_policy),
        (workspace_scope, org_policy),
        (org_scope, session_default.policy),
    ] {
        let KeepWarmAnswer::Cleared { cleared } = expect_session_answer(
            &mut socket,
            &target.organization_id,
            &central_session_id,
            &secret,
            KeepWarmOperation::Clear {
                scope,
                harness: registered_harness.clone(),
                model: None,
            },
        )
        .await?
        else {
            return Err("expected Cleared answer".into());
        };
        assert!(cleared);
        let effective =
            resolve_effective_as_runtime(&mut socket, &target.organization_id, &central_session_id)
                .await?;
        assert_eq!(effective.policy, expected_policy);
    }

    let final_effective =
        resolve_effective_as_runtime(&mut socket, &target.organization_id, &central_session_id)
            .await?;
    assert_eq!(
        final_effective.source,
        KeepWarmSourceWire::CompiledDefault {}
    );

    socket.close(CloseCode::Normal, None).await?;
    Ok(())
}

/// Proves deterministic keyset pagination on `List`, invalid-cadence refusal,
/// and scope membership enforcement (`ScopeNotFound`).
pub async fn keep_warm_list_pagination_and_validation(
    fixture: &impl ApprovalLinkFixture,
) -> Result<()> {
    let target = fixture.target()?;
    let mut socket = fixture
        .connect_with_reader(Some(central_link_protocol::MacVocabulary::CURRENT))
        .await?;
    let (central_session_id, secret) =
        register_session(&mut socket, &target.organization_id, CLAUDE_AGENT).await?;

    let rows = [
        (
            KeepWarmScopeWire::Org {
                id: target.organization_id.clone(),
            },
            HarnessKind::Claude,
            KeepWarmPolicyWire::Enabled {
                every_minutes: 45,
                max_pings: 6,
            },
        ),
        (
            KeepWarmScopeWire::Machine {
                id: target.machine_id.clone(),
            },
            HarnessKind::Cursor,
            KeepWarmPolicyWire::Enabled {
                every_minutes: 20,
                max_pings: 2,
            },
        ),
        (
            KeepWarmScopeWire::Session {
                id: central_session_id.clone(),
            },
            HarnessKind::Codex,
            KeepWarmPolicyWire::Disabled {},
        ),
    ];
    for (scope, harness, policy) in rows {
        let _ = expect_session_answer(
            &mut socket,
            &target.organization_id,
            &central_session_id,
            &secret,
            KeepWarmOperation::Set {
                scope,
                harness,
                model: None,
                policy,
            },
        )
        .await?;
    }

    // Page 1 (limit = 2) -> 2 overrides + cursor.
    let KeepWarmAnswer::Listed {
        overrides: page1,
        next: Some(cursor),
    } = expect_session_answer(
        &mut socket,
        &target.organization_id,
        &central_session_id,
        &secret,
        KeepWarmOperation::List {
            after: None,
            limit: Some(2),
        },
    )
    .await?
    else {
        return Err("expected 2-item first page with next cursor".into());
    };
    assert_eq!(page1.len(), 2);
    let last = page1.last().ok_or("expected second item on first page")?;
    assert_eq!(
        cursor,
        KeepWarmOverrideKeyWire {
            scope: last.scope.clone(),
            harness: last.harness.clone(),
            model: None,
        }
    );

    // Page 2 (after = cursor, limit = 2) -> 1 override + next = None.
    let KeepWarmAnswer::Listed {
        overrides: page2,
        next: None,
    } = expect_session_answer(
        &mut socket,
        &target.organization_id,
        &central_session_id,
        &secret,
        KeepWarmOperation::List {
            after: Some(cursor),
            limit: Some(2),
        },
    )
    .await?
    else {
        return Err("expected final 1-item page with no next cursor".into());
    };
    assert_eq!(page2.len(), 1);

    // Out-of-range cadence is refused cleanly without closing the link.
    for invalid_policy in [
        KeepWarmPolicyWire::Enabled {
            every_minutes: 0,
            max_pings: 4,
        },
        KeepWarmPolicyWire::Enabled {
            every_minutes: 1_441,
            max_pings: 4,
        },
        KeepWarmPolicyWire::Enabled {
            every_minutes: 30,
            max_pings: 0,
        },
        KeepWarmPolicyWire::Enabled {
            every_minutes: 30,
            max_pings: 1001,
        },
    ] {
        let refused = send_session_op(
            &mut socket,
            &target.organization_id,
            &central_session_id,
            &secret,
            KeepWarmOperation::Set {
                scope: KeepWarmScopeWire::Org {
                    id: target.organization_id.clone(),
                },
                harness: HarnessKind::Claude,
                model: None,
                policy: invalid_policy,
            },
        )
        .await?;
        assert!(
            matches!(
                refused,
                KeepWarmResult::Refused {
                    code: KeepWarmRefusalCode::InvalidCadence,
                    ..
                }
            ),
            "expected InvalidCadence refusal for {invalid_policy:?}, got {refused:?}"
        );
    }

    // Enabling keep-warm for Antigravity is accepted like any other harness.
    let antigravity_enabled = send_session_op(
        &mut socket,
        &target.organization_id,
        &central_session_id,
        &secret,
        KeepWarmOperation::Set {
            scope: KeepWarmScopeWire::Org {
                id: target.organization_id.clone(),
            },
            harness: HarnessKind::Antigravity,
            model: None,
            policy: KeepWarmPolicyWire::Enabled {
                every_minutes: 30,
                max_pings: 4,
            },
        },
    )
    .await?;
    assert!(
        matches!(
            antigravity_enabled,
            KeepWarmResult::Answered {
                answer: KeepWarmAnswer::Set { .. }
            }
        ),
        "enabled keep-warm for Antigravity must be accepted: {antigravity_enabled:?}"
    );

    // Unknown workspace or session scope is refused with ScopeNotFound.
    let unknown_ws = send_session_op(
        &mut socket,
        &target.organization_id,
        &central_session_id,
        &secret,
        KeepWarmOperation::Set {
            scope: KeepWarmScopeWire::Workspace {
                id: UNKNOWN_WORKSPACE.parse()?,
            },
            harness: HarnessKind::Claude,
            model: None,
            policy: KeepWarmPolicyWire::Disabled {},
        },
    )
    .await?;
    assert!(matches!(
        unknown_ws,
        KeepWarmResult::Refused {
            code: KeepWarmRefusalCode::ScopeNotFound,
            ..
        }
    ));

    let unknown_session_lookup = send_keep_warm_request(
        &mut socket,
        &target.organization_id,
        KeepWarmCallRequest::ResolveForRegisteredSession {
            session_id: UNKNOWN_SESSION.parse()?,
            model: None,
        },
    )
    .await?;
    assert!(matches!(
        unknown_session_lookup,
        KeepWarmResult::Refused {
            code: KeepWarmRefusalCode::ScopeNotFound,
            ..
        }
    ));

    heartbeat(&mut socket).await?;
    socket.close(CloseCode::Normal, None).await?;
    Ok(())
}

/// Proves forged session secret refusal (`SessionProofNotAccepted`), link-target
/// isolation (`WrongTarget`), and foreign-org scope isolation (`WrongOrganization`).
pub async fn keep_warm_cross_organization_scope_is_refused(
    fixture: &impl ApprovalLinkFixture,
) -> Result<()> {
    let target = fixture.target()?;
    let foreign_org = OrganizationId::try_from(FOREIGN_ORG.to_owned())?;
    let mut socket = fixture
        .connect_with_reader(Some(central_link_protocol::MacVocabulary::CURRENT))
        .await?;
    let (central_session_id, secret) =
        register_session(&mut socket, &target.organization_id, CLAUDE_AGENT).await?;

    // 1. Forged session secret is refused with SessionProofNotAccepted.
    let forged = call::<KeepWarmCommandRpc>(
        &mut socket,
        &target.organization_id,
        KeepWarmCallRequest::Session {
            session_id: central_session_id.clone(),
            secret: SessionSecret::from_bytes(&[0x5a; 32]),
            operation: KeepWarmOperation::Set {
                scope: KeepWarmScopeWire::Org {
                    id: target.organization_id.clone(),
                },
                harness: HarnessKind::Claude,
                model: None,
                policy: KeepWarmPolicyWire::Disabled {},
            },
        },
    )
    .await?;
    assert_eq!(
        forged,
        TypedCallResult::Refused {
            reason: LinkCallRefusal::SessionProofNotAccepted,
        }
    );

    // 2. Targeting a foreign organization on the link envelope is refused as WrongTarget.
    let wrong_target = call::<KeepWarmCommandRpc>(
        &mut socket,
        &foreign_org,
        KeepWarmCallRequest::Session {
            session_id: central_session_id.clone(),
            secret: secret.clone(),
            operation: KeepWarmOperation::List {
                after: None,
                limit: Some(10),
            },
        },
    )
    .await?;
    assert_eq!(
        wrong_target,
        TypedCallResult::Refused {
            reason: LinkCallRefusal::WrongTarget,
        }
    );

    // 3. Setting an override for a foreign org scope is refused with WrongOrganization.
    let wrong_scope = send_session_op(
        &mut socket,
        &target.organization_id,
        &central_session_id,
        &secret,
        KeepWarmOperation::Set {
            scope: KeepWarmScopeWire::Org { id: foreign_org },
            harness: HarnessKind::Claude,
            model: None,
            policy: KeepWarmPolicyWire::Disabled {},
        },
    )
    .await?;
    assert!(
        matches!(
            wrong_scope,
            KeepWarmResult::Refused {
                code: KeepWarmRefusalCode::WrongOrganization,
                ..
            }
        ),
        "expected WrongOrganization refusal for foreign org scope, got {wrong_scope:?}"
    );

    heartbeat(&mut socket).await?;
    socket.close(CloseCode::Normal, None).await?;
    Ok(())
}
