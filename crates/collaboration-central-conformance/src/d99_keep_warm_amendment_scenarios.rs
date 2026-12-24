#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Dual-host conformance for the D99 keep-warm amendment over the real
//! authenticated machine link: compiled defaults per harness, a Cursor
//! model-specific override, and the session's own toggle capped by an owner
//! disable. Tokio and Cloudflare Workerd run these exact journeys.
use crate::{
    ConformanceResult as Result,
    approval_link_scenarios::{ApprovalLinkFixture, heartbeat},
    session_link_scenarios::{SESSION_WORKSPACE, answer, call, register},
};
use central_link_protocol::{
    keep_warm_rpc::{
        CentralSessionId, EffectiveKeepWarmView, HarnessKind, KeepWarmAnswer, KeepWarmCallRequest,
        KeepWarmCommandRpc, KeepWarmModelWire, KeepWarmOperation, KeepWarmPolicyWire,
        KeepWarmRefusalCode, KeepWarmResult, KeepWarmScopeWire, KeepWarmSourceWire, OrganizationId,
        SessionSecret,
    },
    session_lifecycle_rpc::RegisterFleetSessionRpc,
};
use fleet_identity_protocol::RegisterFleetSessionReply;
use reqwest_websocket::{CloseCode, WebSocket};

/// A live session the fixture machine registers for `program`.
struct Registered {
    session: CentralSessionId,
    secret: SessionSecret,
}

async fn register_program(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    agent_session: &str,
    program: impl Into<fleet_identity_protocol::AgentProgram>,
) -> Result<Registered> {
    let mut request = register(agent_session)?;
    request.agent_program = program.into();
    let reply = call::<RegisterFleetSessionRpc>(socket, organization, request).await?;
    let RegisterFleetSessionReply::Registered {
        central_session_id,
        secret,
        ..
    } = answer::<RegisterFleetSessionRpc>(reply, organization)?
    else {
        return Err("Register did not register the session".into());
    };
    Ok(Registered {
        session: central_session_id,
        secret,
    })
}

async fn keep_warm(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    request: KeepWarmCallRequest,
) -> Result<KeepWarmResult> {
    let reply = call::<KeepWarmCommandRpc>(socket, organization, request).await?;
    Ok(answer::<KeepWarmCommandRpc>(reply, organization)?.result)
}

async fn as_session(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    caller: &Registered,
    operation: KeepWarmOperation,
) -> Result<KeepWarmResult> {
    keep_warm(
        socket,
        organization,
        KeepWarmCallRequest::Session {
            session_id: caller.session.clone(),
            secret: caller.secret.clone(),
            operation,
        },
    )
    .await
}

async fn runtime_effective(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    session: &CentralSessionId,
    model: Option<&str>,
) -> Result<EffectiveKeepWarmView> {
    let model = model.map(KeepWarmModelWire::normalize).transpose()?;
    match keep_warm(
        socket,
        organization,
        KeepWarmCallRequest::ResolveForRegisteredSession {
            session_id: session.clone(),
            model,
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

async fn set(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    caller: &Registered,
    (scope, harness, model): (KeepWarmScopeWire, HarnessKind, Option<&str>),
    policy: KeepWarmPolicyWire,
) -> Result<KeepWarmResult> {
    let model = model.map(KeepWarmModelWire::normalize).transpose()?;
    as_session(
        socket,
        organization,
        caller,
        KeepWarmOperation::Set {
            scope,
            harness,
            model,
            policy,
        },
    )
    .await
}

async fn toggle(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    caller: &Registered,
    enabled: bool,
) -> Result<EffectiveKeepWarmView> {
    toggle_running(socket, organization, caller, enabled, None).await
}

/// The caller's own toggle, naming the model it runs.
async fn toggle_running(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    caller: &Registered,
    enabled: bool,
    model: Option<&str>,
) -> Result<EffectiveKeepWarmView> {
    let model = model.map(KeepWarmModelWire::normalize).transpose()?;
    match as_session(
        socket,
        organization,
        caller,
        KeepWarmOperation::SetSessionToggle { enabled, model },
    )
    .await?
    {
        KeepWarmResult::Answered {
            answer:
                KeepWarmAnswer::SessionToggle {
                    session_id,
                    enabled: stored,
                    effective,
                },
        } if session_id == caller.session && stored == enabled => Ok(effective),
        other @ (KeepWarmResult::Answered { .. } | KeepWarmResult::Refused { .. }) => {
            Err(format!("expected own SessionToggle answer, got {other:?}").into())
        }
    }
}

fn enabled(every_minutes: u16, for_hours: u16) -> KeepWarmPolicyWire {
    KeepWarmPolicyWire::Enabled {
        every_minutes,
        for_hours,
    }
}

/// Antigravity resolves to its compiled 25m/4h and Cursor to disabled with no
/// override; a Cursor model override at the machine applies to a session
/// running that model only.
pub async fn keep_warm_antigravity_default_and_cursor_model_override(
    fixture: &impl ApprovalLinkFixture,
) -> Result<()> {
    let target = fixture.target()?;
    let organization = &target.organization_id;
    let mut socket = fixture.connect_without_capabilities().await?;
    let custom = register_program(
        &mut socket,
        organization,
        "d99-custom",
        fleet_identity_protocol::AgentProgram::Custom {
            id: "example".parse()?,
            name: "Example".parse()?,
        },
    )
    .await?;
    for result in [
        keep_warm(
            &mut socket,
            organization,
            KeepWarmCallRequest::ResolveForRegisteredSession {
                session_id: custom.session.clone(),
                model: None,
            },
        )
        .await?,
        as_session(
            &mut socket,
            organization,
            &custom,
            KeepWarmOperation::SetSessionToggle {
                enabled: true,
                model: None,
            },
        )
        .await?,
    ] {
        assert!(
            matches!(
                result,
                KeepWarmResult::Refused {
                    code: KeepWarmRefusalCode::AgentHasNoKeepWarm,
                    ..
                }
            ),
            "{result:?}"
        );
    }
    let antigravity = register_program(
        &mut socket,
        organization,
        "d99-amend-antigravity",
        HarnessKind::Antigravity,
    )
    .await?;
    let cursor = register_program(
        &mut socket,
        organization,
        "d99-amend-cursor",
        HarnessKind::Cursor,
    )
    .await?;

    let agy = runtime_effective(&mut socket, organization, &antigravity.session, None).await?;
    assert_eq!(agy.policy, enabled(25, 4));
    assert_eq!(agy.source, KeepWarmSourceWire::CompiledDefault {});
    assert!(agy.session_toggle_enabled);
    let cursor_default =
        runtime_effective(&mut socket, organization, &cursor.session, None).await?;
    assert_eq!(cursor_default.policy, KeepWarmPolicyWire::Disabled {});

    let machine = KeepWarmScopeWire::Machine {
        id: target.machine_id.clone(),
    };
    let KeepWarmResult::Answered {
        answer: KeepWarmAnswer::Set { override_row },
    } = set(
        &mut socket,
        organization,
        &cursor,
        (machine.clone(), HarnessKind::Cursor, Some(" GPT-5 ")),
        enabled(20, 2),
    )
    .await?
    else {
        return Err("expected the Cursor model override to be set".into());
    };
    assert_eq!(
        override_row.model.as_ref().map(KeepWarmModelWire::as_str),
        Some("gpt-5")
    );

    let on_gpt =
        runtime_effective(&mut socket, organization, &cursor.session, Some("gpt-5")).await?;
    assert_eq!(on_gpt.policy, enabled(20, 2));
    assert_eq!(
        on_gpt.source,
        KeepWarmSourceWire::Override {
            scope: machine.clone(),
            override_id: override_row.override_id.clone(),
            model: override_row.model.clone(),
        }
    );
    for other in [Some("composer-1"), None] {
        let resolved = runtime_effective(&mut socket, organization, &cursor.session, other).await?;
        assert_eq!(
            resolved.policy,
            KeepWarmPolicyWire::Disabled {},
            "{other:?}"
        );
        assert_eq!(resolved.source, KeepWarmSourceWire::CompiledDefault {});
    }

    // A model override at a session scope is refused.
    let refused = set(
        &mut socket,
        organization,
        &cursor,
        (
            KeepWarmScopeWire::Session {
                id: cursor.session.clone(),
            },
            HarnessKind::Cursor,
            Some("gpt-5"),
        ),
        enabled(20, 2),
    )
    .await?;
    assert!(
        matches!(
            refused,
            KeepWarmResult::Refused {
                code: KeepWarmRefusalCode::InvalidModel,
                ..
            }
        ),
        "{refused:?}"
    );

    heartbeat(&mut socket).await?;
    socket.close(CloseCode::Normal, None).await?;
    Ok(())
}

/// A session turns itself off (paused with the inherited cadence reported)
/// and on (exactly restored), and an owner disable at its workspace holds
/// whatever it toggles.
pub async fn keep_warm_session_toggle_is_capped_by_owner_disable(
    fixture: &impl ApprovalLinkFixture,
) -> Result<()> {
    let target = fixture.target()?;
    let organization = &target.organization_id;
    let mut socket = fixture.connect_without_capabilities().await?;
    let session = register_program(
        &mut socket,
        organization,
        "d99-amend-toggle",
        HarnessKind::Antigravity,
    )
    .await?;
    let inherited = runtime_effective(&mut socket, organization, &session.session, None).await?;

    let off = toggle(&mut socket, organization, &session, false).await?;
    assert_eq!(off.policy, KeepWarmPolicyWire::Disabled {});
    assert_eq!(
        off.source,
        KeepWarmSourceWire::SessionToggleOff {
            inherited_every_minutes: 25,
            inherited_for_hours: 4,
        }
    );
    assert!(!off.session_toggle_enabled);
    assert_eq!(
        runtime_effective(&mut socket, organization, &session.session, None).await?,
        off,
        "the Mac's lookup sees the same pause"
    );

    let on = toggle(&mut socket, organization, &session, true).await?;
    assert_eq!(
        on, inherited,
        "turning on restores exactly what it inherits"
    );

    let workspace = KeepWarmScopeWire::Workspace {
        id: SESSION_WORKSPACE.parse()?,
    };
    let KeepWarmResult::Answered {
        answer: KeepWarmAnswer::Set { override_row },
    } = set(
        &mut socket,
        organization,
        &session,
        (workspace.clone(), HarnessKind::Antigravity, None),
        KeepWarmPolicyWire::Disabled {},
    )
    .await?
    else {
        return Err("expected the owner disable to be set".into());
    };
    for wanted in [true, false, true] {
        let capped = toggle(&mut socket, organization, &session, wanted).await?;
        assert_eq!(
            capped.policy,
            KeepWarmPolicyWire::Disabled {},
            "toggle {wanted}"
        );
        assert_eq!(
            capped.source,
            KeepWarmSourceWire::Override {
                scope: workspace.clone(),
                override_id: override_row.override_id.clone(),
                model: None,
            }
        );
    }

    heartbeat(&mut socket).await?;
    socket.close(CloseCode::Normal, None).await?;
    Ok(())
}

/// A self-toggle naming the session's model is answered with exactly the
/// policy the Mac's runtime lookup resolves for that model: an enabled model
/// override pauses with its cadence and is restored, and a disabled model
/// override stays disabled whatever the toggle.
pub async fn keep_warm_model_toggle_matches_the_runtime_lookup(
    fixture: &impl ApprovalLinkFixture,
) -> Result<()> {
    let target = fixture.target()?;
    let organization = &target.organization_id;
    let mut socket = fixture.connect_without_capabilities().await?;
    let cursor = register_program(
        &mut socket,
        organization,
        "d99-amend-model-toggle",
        HarnessKind::Cursor,
    )
    .await?;
    let machine = KeepWarmScopeWire::Machine {
        id: target.machine_id.clone(),
    };
    let org = KeepWarmScopeWire::Org {
        id: organization.clone(),
    };
    let mut ids = Vec::new();
    for (scope, model, policy) in [
        (machine.clone(), Some("gpt-5"), enabled(20, 2)),
        (
            machine.clone(),
            Some("composer-1"),
            KeepWarmPolicyWire::Disabled {},
        ),
        (org.clone(), None, enabled(30, 3)),
    ] {
        let KeepWarmResult::Answered {
            answer: KeepWarmAnswer::Set { override_row },
        } = set(
            &mut socket,
            organization,
            &cursor,
            (scope, HarnessKind::Cursor, model),
            policy,
        )
        .await?
        else {
            return Err(format!("expected the {model:?} override to be set").into());
        };
        ids.push(override_row.override_id);
    }
    let source = |scope: &KeepWarmScopeWire, index: usize, model: Option<&str>| {
        Ok::<_, Box<dyn std::error::Error + Send + Sync>>(KeepWarmSourceWire::Override {
            scope: scope.clone(),
            override_id: ids
                .get(index)
                .cloned()
                .ok_or("no override was set at that index")?,
            model: model.map(KeepWarmModelWire::normalize).transpose()?,
        })
    };

    // (model, toggle, expected policy, expected source) — each answer must
    // equal the runtime lookup for the same model right after it.
    let cases = [
        (
            Some("gpt-5"),
            false,
            KeepWarmPolicyWire::Disabled {},
            KeepWarmSourceWire::SessionToggleOff {
                inherited_every_minutes: 20,
                inherited_for_hours: 2,
            },
        ),
        (
            Some("gpt-5"),
            true,
            enabled(20, 2),
            source(&machine, 0, Some("gpt-5"))?,
        ),
        (
            Some("composer-1"),
            true,
            KeepWarmPolicyWire::Disabled {},
            source(&machine, 1, Some("composer-1"))?,
        ),
        (
            Some("composer-1"),
            false,
            KeepWarmPolicyWire::Disabled {},
            source(&machine, 1, Some("composer-1"))?,
        ),
        (None, true, enabled(30, 3), source(&org, 2, None)?),
    ];
    for (model, wanted, policy, expected_source) in cases {
        let answered = toggle_running(&mut socket, organization, &cursor, wanted, model).await?;
        let runtime = runtime_effective(&mut socket, organization, &cursor.session, model).await?;
        assert_eq!(answered, runtime, "model {model:?}, toggle {wanted}");
        assert_eq!(answered.policy, policy, "model {model:?}, toggle {wanted}");
        assert_eq!(
            answered.source, expected_source,
            "model {model:?}, toggle {wanted}"
        );
        assert_eq!(
            answered
                .subject
                .model
                .as_ref()
                .map(KeepWarmModelWire::as_str),
            model
        );
        assert_eq!(answered.session_toggle_enabled, wanted);
    }

    heartbeat(&mut socket).await?;
    socket.close(CloseCode::Normal, None).await?;
    Ok(())
}
