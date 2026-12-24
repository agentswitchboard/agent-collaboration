use super::{
    Actor, Envelope, HandoffPeer, HarnessAccountsFixture, Links, Result, json, person, person_link,
    uuid_key,
};
use crate::signin_fixtures::OWNER;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use central_link_protocol::{
    CentralLinkRpc, DataFrame,
    harness_accounts_mac_rpc::{
        PublishMachineHarnessSnapshot, PublishMachineHarnessSnapshotRefusal as Denied,
        PublishMachineHarnessSnapshotReply as Publish, PublishMachineHarnessSnapshotRpc,
        RegisterMachineHandoffKey, RegisterMachineHandoffKeyRefusal as KeyDenied,
        RegisterMachineHandoffKeyReply as KeyReply, RegisterMachineHandoffKeyRpc,
    },
    person_link_rpc::{
        ListMachineHarnessSnapshots, ListMachineHarnessSnapshotsReply,
        ListMachineHarnessSnapshotsRpc, MachineHandoffPublicKeyWire, MachineHarnessSnapshotWire,
        ReadWorkspaceHarnessUsage, ReadWorkspaceHarnessUsageReply, ReadWorkspaceHarnessUsageRpc,
    },
};
use futures_util::SinkExt;
use reqwest_websocket::Message;

fn snapshot(
    l: &Links,
    personal: bool,
    revision: u32,
    now: i64,
) -> Result<MachineHarnessSnapshotWire> {
    let org = &l.target.organization_id;
    let (scope, credential, label, id) = if personal {
        (
            format!("personal:{OWNER}"),
            json!({"kind":"personal","ownerPersonId":OWNER}),
            "Owner only",
            0xaa21,
        )
    } else {
        (
            format!("org_commercial:{}", org.as_str()),
            json!({"kind":"orgCommercial","organizationId":org}),
            "Shared",
            0xaa22,
        )
    };
    Ok(serde_json::from_value(json!({
        "machineId":l.target.machine_id,"enrollmentId":l.target.enrollment_id,"routerRunId":l.target.router_run_id,
        "harness":"codex","scopeKey":scope,"snapshotRevision":revision.to_string(),"observedAtMs":now*1000,
        "handoffKey":null,"profiles":[{
            "profileId":uuid_key(id),"principalSlotId":null,"label":label,"harness":"codex",
            "credentialClass":credential,"adminStatus":"enabled","healthState":"healthy","principalState":"authenticated",
            "runtimeState":"ready","vaultLeaseState":"unconfigured","creditPolicy":"disallow","creditsSummary":{"kind":"none"},
            "creditsBlockedByPolicy":false,"weeklyQuotaFloorBps":null,"windows":[],"ineligibilityReason":null,
            "load":{"activeSessions":0,"inFlightReservations":0,"fiveMinLoadUnits":0,"runRateBpsPerHour":null,"confidence":"unknown"}
        }],"exhaustion":{"exhaustionEpisodeStateTag":"available","earliestResetAtMs":null,
        "timeUntilEarliestResetMs":null,"usableCount":1,"blockedCount":0,"blockedWithCreditsCount":0,"reasons":[]}
    }))?)
}

pub(super) fn list(l: &Links) -> Result<ListMachineHarnessSnapshots> {
    Ok(ListMachineHarnessSnapshots {
        operation_id: uuid_key(l.serial()?).parse()?,
        machine_id: Some(l.target.machine_id.clone()),
        harness: None,
        after: None,
        limit: 10u16.try_into()?,
    })
}
pub(super) fn usage(l: &Links) -> Result<ReadWorkspaceHarnessUsage> {
    Ok(ReadWorkspaceHarnessUsage {
        operation_id: uuid_key(l.serial()?).parse()?,
        workspace_id: l.workspace.clone(),
        after: None,
        limit: 10u16.try_into()?,
    })
}

async fn pages(l: &mut Links, expected: &[MachineHarnessSnapshotWire]) -> Result<()> {
    let page = l.owner::<ListMachineHarnessSnapshotsRpc>(list(l)?).await?;
    assert_eq!(
        page,
        ListMachineHarnessSnapshotsReply::Page {
            snapshots: expected.to_vec(),
            next: None
        }
    );
    let page = l.owner::<ReadWorkspaceHarnessUsageRpc>(usage(l)?).await?;
    assert_eq!(
        page,
        ReadWorkspaceHarnessUsageReply::Page {
            snapshots: expected.to_vec(),
            next: None
        }
    );
    Ok(())
}

async fn visibility(
    f: &impl HarnessAccountsFixture,
    l: &mut Links,
    shared: &MachineHarnessSnapshotWire,
    private: &MachineHarnessSnapshotWire,
) -> Result<()> {
    pages(l, &[shared.clone(), private.clone()]).await?;
    let owner = std::mem::replace(&mut l.owner, person(f, Actor::Operator).await?);
    pages(l, std::slice::from_ref(shared)).await?;
    l.owner = owner;
    Ok(())
}

async fn register(l: &mut Links, key: MachineHandoffPublicKeyWire) -> Result<KeyReply> {
    l.machine::<RegisterMachineHandoffKeyRpc>(RegisterMachineHandoffKey {
        operation_id: uuid_key(l.serial()?).parse()?,
        key,
    })
    .await
}

async fn publish(l: &mut Links, snapshot: MachineHarnessSnapshotWire) -> Result<Publish> {
    l.machine::<PublishMachineHarnessSnapshotRpc>(PublishMachineHarnessSnapshot { snapshot })
        .await
}

async fn reject_short_key(
    f: &impl HarnessAccountsFixture,
    key: &MachineHandoffPublicKeyWire,
) -> Result<()> {
    let mut l = Links::open(f, 0xaa30).await?;
    let request = RegisterMachineHandoffKeyRpc::request(Envelope {
        target: l.target,
        body: RegisterMachineHandoffKey {
            operation_id: uuid_key(0xaa31).parse()?,
            key: key.clone(),
        },
    });
    let mut raw = serde_json::to_value(DataFrame::CallCentral {
        correlation_id: uuid_key(0xaa32).parse()?,
        request: Box::new(request),
    })?;
    let field = raw
        .pointer_mut("/request/envelope/body/key/mlDsa65PublicKeyB64")
        .ok_or("missing wire key")?;
    *field = json!(STANDARD.encode(vec![7; 1951]));
    l.machine.send(Message::Text(raw.to_string())).await?;
    let Message::Close { code, .. } = person_link::read(&mut l.machine, "short key close").await?
    else {
        return Err("short key reached dispatch".into());
    };
    assert_eq!(u16::from(code), f.invalid_machine_frame_close());
    Ok(())
}

pub(super) async fn register_and_reopen(
    f: &mut impl HarnessAccountsFixture,
    peer: &impl HandoffPeer,
    replacement: &impl HandoffPeer,
) -> Result<Links> {
    let enrollment = f.machine_a()?.enrollment_id;
    let key = peer.public_key(&enrollment)?;
    let other = replacement.public_key(&enrollment)?;
    reject_short_key(f, &key).await?;
    assert_eq!(
        super::count(f, "SELECT count(*) FROM machine_handoff_keys", false).await?,
        0
    );
    let mut l = Links::open(f, 0xaa33).await?;
    let mut wrong = key.clone();
    wrong.kid = other.kid.clone();
    assert_eq!(
        register(&mut l, wrong).await?,
        KeyReply::Refused {
            reason: KeyDenied::InvalidHandoffKey {}
        }
    );
    for _ in 0..2 {
        assert_eq!(register(&mut l, key.clone()).await?, KeyReply::Accepted {});
    }
    assert_eq!(
        register(&mut l, other.clone()).await?,
        KeyReply::Refused {
            reason: KeyDenied::HandoffKeyAlreadyRegistered {}
        }
    );
    let mut private = snapshot(&l, true, 3, f.now_seconds())?;
    let mut shared = snapshot(&l, false, 3, f.now_seconds())?;
    for row in [&private, &shared] {
        assert_eq!(publish(&mut l, row.clone()).await?, Publish::Accepted {});
        for revision in ["2", "3"] {
            let mut stale = row.clone();
            stale.snapshot_revision = revision.to_owned().try_into()?;
            assert_eq!(
                publish(&mut l, stale).await?,
                Publish::Refused {
                    reason: Denied::StaleSnapshot {}
                }
            );
        }
    }
    shared.handoff_key = Some(key.clone());
    private.handoff_key = Some(key.clone());
    visibility(f, &mut l, &shared, &private).await?;
    let mut l = l.reopen(f, 0xaa34).await?;
    visibility(f, &mut l, &shared, &private).await?;
    assert_eq!(
        register(&mut l, other).await?,
        KeyReply::Refused {
            reason: KeyDenied::HandoffKeyAlreadyRegistered {}
        }
    );
    let mut restarted = snapshot(&l, true, 1, f.now_seconds())?;
    assert_eq!(
        publish(&mut l, restarted.clone()).await?,
        Publish::Accepted {}
    );
    restarted.handoff_key = Some(key);
    visibility(f, &mut l, &shared, &restarted).await?;
    Ok(l)
}
