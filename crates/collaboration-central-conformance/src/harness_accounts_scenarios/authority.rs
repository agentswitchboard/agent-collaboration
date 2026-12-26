//! Check the person gate before and after the Mac advertises its handlers.
use super::{
    Actor, Envelope, HarnessAccountsFixture, Links, MacCall, MacCallReply, Result, TypedCallResult,
    account_visibility, count, heartbeat, onboarding, person, projection, send_person_call,
    uuid_key,
};
use crate::portable_session_scenarios::owner_witness::receive_person_result;
use central_link_protocol::{
    CentralLinkRpc, LinkCallRefusal,
    harness_accounts_mac_rpc::ApplyMachineProfilePolicyReply,
    person_link_rpc::{
        HarnessAccountKindWire as Harness, ListMachineHarnessSnapshotsRpc,
        MachineOnboardingRefusal as BeginDenied, MachineOnboardingReply as BeginReply,
        MachineOnboardingRpc, OnboardingMethodWire, ReadWorkspaceHarnessUsageRpc,
        SetMachineProfilePolicy, SetMachineProfilePolicyRefusal as PolicyDenied,
        SetMachineProfilePolicyReply as PolicyReply, SetMachineProfilePolicyRpc,
        WorkspaceExtensionBundleWire, WorkspaceExtensionsOp,
        WorkspaceExtensionsRefusal as ExtensionDenied, WorkspaceExtensionsReply as ExtensionReply,
        WorkspaceExtensionsRpc,
    },
};
use fleet_identity_protocol::OrganizationId;
use reqwest_websocket::WebSocket;

fn policy(links: &Links, harness: Harness, floor: u16) -> Result<SetMachineProfilePolicy> {
    Ok(SetMachineProfilePolicy {
        operation_id: uuid_key(links.serial()?).parse()?,
        machine_id: links.target.machine_id.clone(),
        harness,
        profile_id: uuid_key(0xaa21).try_into()?,
        credit_policy: None,
        weekly_quota_floor_bps: Some(Some(floor)),
    })
}

async fn gateway_denied<R: CentralLinkRpc<Target = OrganizationId>>(
    socket: &mut WebSocket,
    links: &Links,
    body: R::Request,
    serial: u32,
) -> Result<()> {
    let request = R::request(Envelope {
        target: links.target.organization_id.clone(),
        body,
    });
    let id = send_person_call(socket, request, serial).await?;
    assert!(matches!(
        receive_person_result(socket, &id, "gateway refusal").await?,
        TypedCallResult::Refused {
            reason: LinkCallRefusal::NotPermitted
        }
    ));
    Ok(())
}

async fn gateway_isolation(f: &impl HarnessAccountsFixture, links: &Links) -> Result<()> {
    let mut socket = person(f, Actor::Gateway).await?;
    gateway_denied::<ListMachineHarnessSnapshotsRpc>(
        &mut socket,
        links,
        account_visibility::list(links)?,
        0xad01,
    )
    .await?;
    gateway_denied::<ReadWorkspaceHarnessUsageRpc>(
        &mut socket,
        links,
        account_visibility::usage(links)?,
        0xad02,
    )
    .await?;
    gateway_denied::<SetMachineProfilePolicyRpc>(
        &mut socket,
        links,
        policy(links, Harness::Codex, 0)?,
        0xad03,
    )
    .await?;
    gateway_denied::<MachineOnboardingRpc>(
        &mut socket,
        links,
        onboarding::begin(links, OnboardingMethodWire::SetupToken)?,
        0xad04,
    )
    .await?;
    gateway_denied::<WorkspaceExtensionsRpc>(
        &mut socket,
        links,
        projection::upsert(links)?,
        0xad05,
    )
    .await?;
    gateway_denied::<WorkspaceExtensionsRpc>(&mut socket, links, projection::sync(links)?, 0xad06)
        .await
}

async fn denied_writes(
    f: &impl HarnessAccountsFixture,
    links: &mut Links,
    actor: Actor,
) -> Result<()> {
    let member = matches!(actor, Actor::Operator);
    let owner = std::mem::replace(&mut links.owner, person(f, actor).await?);
    let within_seconds = 3600u32.try_into()?;
    let factor = ExtensionDenied::SecondFactorRequired { within_seconds };
    assert_eq!(
        links
            .owner::<SetMachineProfilePolicyRpc>(policy(links, Harness::Codex, 0)?)
            .await?,
        PolicyReply::Refused {
            reason: if member {
                PolicyDenied::NotMachineOwner {}
            } else {
                PolicyDenied::SecondFactorRequired { within_seconds }
            }
        }
    );
    assert_eq!(
        links
            .owner::<MachineOnboardingRpc>(onboarding::begin(
                links,
                OnboardingMethodWire::SetupToken
            )?)
            .await?,
        BeginReply::Refused {
            reason: if member {
                BeginDenied::NotMachineOwner {}
            } else {
                BeginDenied::SecondFactorRequired { within_seconds }
            }
        }
    );
    assert_eq!(
        links
            .owner::<WorkspaceExtensionsRpc>(projection::upsert(links)?)
            .await?,
        ExtensionReply::Refused {
            reason: if member {
                ExtensionDenied::NotWorkspaceManager {}
            } else {
                factor.clone()
            }
        }
    );
    assert_eq!(
        links
            .owner::<WorkspaceExtensionsRpc>(projection::sync(links)?)
            .await?,
        ExtensionReply::Refused {
            reason: if member {
                ExtensionDenied::NotMachineOwner {}
            } else {
                factor
            }
        }
    );
    links.owner = owner;
    heartbeat(&mut links.machine).await
}

async fn invalid_requests_keep_owner_connected(
    links: &mut Links,
    bundle: &WorkspaceExtensionBundleWire,
) -> Result<()> {
    let read = WorkspaceExtensionsOp::ReadBundle {
        workspace_id: links.workspace.clone(),
    };
    let unchanged = ExtensionReply::Bundle {
        bundle: bundle.clone(),
    };
    for (harness, floor, reason) in [
        (
            Harness::Codex,
            1501,
            PolicyDenied::InvalidWeeklyQuotaFloor {},
        ),
        (Harness::Cursor, 1, PolicyDenied::CursorFloorUnsupported {}),
    ] {
        assert_eq!(
            links
                .owner::<SetMachineProfilePolicyRpc>(policy(links, harness, floor)?)
                .await?,
            PolicyReply::Refused { reason }
        );
        assert_eq!(
            links.owner::<WorkspaceExtensionsRpc>(read.clone()).await?,
            unchanged
        );
    }
    let mut op = projection::upsert(links)?;
    let WorkspaceExtensionsOp::UpsertBundle {
        skills,
        expected_revision,
        ..
    } = &mut op
    else {
        return Err("expected bundle upsert".into());
    };
    *expected_revision = Some(bundle.bundle_revision);
    let file = skills
        .first_mut()
        .and_then(|skill| skill.relative_files.first_mut())
        .ok_or("expected skill file in upsert fixture")?;
    file.path = "../escape".into();
    assert_eq!(
        links.owner::<WorkspaceExtensionsRpc>(op).await?,
        ExtensionReply::Refused {
            reason: ExtensionDenied::InvalidSkillBundle {}
        }
    );
    assert_eq!(
        links.owner::<WorkspaceExtensionsRpc>(read).await?,
        unchanged
    );
    heartbeat(&mut links.machine).await
}

pub(super) async fn check_authority(
    f: &impl HarnessAccountsFixture,
    links: &mut Links,
) -> Result<WorkspaceExtensionBundleWire> {
    gateway_isolation(f, links).await?;
    for actor in [
        Actor::Factor("app", 1),
        Actor::Factor("recoveryCode", 1),
        Actor::Factor("passkey", 3601),
        Actor::Operator,
    ] {
        denied_writes(f, links, actor).await?;
    }
    assert_eq!(
        count(f, "SELECT count(*) FROM workspace_extension_bundles", true).await?,
        0
    );
    let ExtensionReply::Bundle { bundle } = links
        .owner::<WorkspaceExtensionsRpc>(projection::upsert(links)?)
        .await?
    else {
        return Err("manager upsert refused".into());
    };
    assert_eq!(bundle.bundle_revision, 1);
    assert_eq!(bundle.workspace_id, links.workspace);
    assert_eq!(bundle.skills, projection::skills());
    assert_eq!(
        links
            .owner::<SetMachineProfilePolicyRpc>(policy(links, Harness::Codex, 0)?)
            .await?,
        PolicyReply::Refused {
            reason: PolicyDenied::MachineCapabilityUnsupported {}
        }
    );
    assert_eq!(
        links
            .owner::<MachineOnboardingRpc>(onboarding::begin(
                links,
                OnboardingMethodWire::SetupToken
            )?)
            .await?,
        BeginReply::Refused {
            reason: BeginDenied::MachineCapabilityUnsupported {}
        }
    );
    assert_eq!(
        links
            .owner::<WorkspaceExtensionsRpc>(projection::sync(links)?)
            .await?,
        ExtensionReply::Refused {
            reason: ExtensionDenied::MachineCapabilityUnsupported {}
        }
    );
    assert_eq!(
        count(
            f,
            "SELECT count(*) FROM machine_onboarding_ceremonies",
            false
        )
        .await?,
        0
    );
    assert_eq!(
        count(
            f,
            "SELECT count(*) FROM workspace_extension_projections",
            true
        )
        .await?,
        0
    );
    heartbeat(&mut links.machine).await?;
    links.advertise().await?;
    invalid_requests_keep_owner_connected(links, &bundle).await?;
    for floor in [0, 1500] {
        let patch = policy(links, Harness::Codex, floor)?;
        let reply = links
            .relay::<SetMachineProfilePolicyRpc>(patch.clone(), |call, target| {
                let MacCall::ApplyMachineProfilePolicy(request) = call else {
                    return Err("expected policy relay".into());
                };
                assert_eq!(&request.target, target);
                assert_eq!(request.body.policy, patch);
                Ok(MacCallReply::ApplyMachineProfilePolicy(Envelope {
                    target: request.target,
                    body: ApplyMachineProfilePolicyReply::Accepted {},
                }))
            })
            .await?;
        assert_eq!(
            reply,
            PolicyReply::Applied {
                profile_id: patch.profile_id
            }
        );
    }
    Ok(bundle)
}
