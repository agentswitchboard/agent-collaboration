//! One public-link history leaves rows in both stores for the final scan.
mod account_visibility;
mod authority;
mod onboarding;
mod projection;
pub mod unreadable;

use crate::{
    ConformanceResult as Result,
    approval_link_scenarios::{announce_mac_calls, heartbeat, receive_frame, register_run},
    portable_session_scenarios::{
        PortableSessionFixture, install_owner_and_member_floors,
        owner_witness::{membership_call, send_person_call},
        send_machine_frame, uuid_key,
    },
    signin_fixtures::{
        Person,
        person_link::{self, LinkRoute},
    },
};
use approval_request_protocol::RegisterRunReply;
use central_link_protocol::{
    CentralLinkRpc, CorrelationId, DataFrame, FrameDirection, LinkFrame, MacCall, MacCallKind,
    MacCallReply, TypedCallResult, decode_text,
    harness_accounts_mac_rpc::{BeginMachineOnboarding, HarnessMachineTarget},
    person_link_rpc::{
        MachineHandoffPublicKeyWire, OnboardingChallengeWire, SealedHandoffEnvelopeWire,
        WorkspaceMembershipReply, WorkspaceMembershipRequest,
    },
};
use central_storage::{SqlValue, Statement};
use fleet_identity_protocol::{EnrollmentId, OrganizationId};
use fleet_rpc::Envelope;
use reqwest_websocket::{Message, WebSocket};
use serde_json::json;
use workspace_ids::WorkspaceId;
use workspace_model::workspace_membership::WorkspaceRole;

pub trait HarnessAccountsFixture: PortableSessionFixture {
    fn write_projections(
        &self,
        batch: central_storage::StatementBatch,
    ) -> impl Future<Output = Result<()>>;
    fn public_client(&self) -> Result<reqwest::Client>;
    fn public_origin(&self) -> String;
    fn invalid_machine_frame_close(&self) -> u16;
    /// Inspect the writes while the stores are live, before SQLite can checkpoint the WAL.
    fn scan_live_stores(&self, material: &ScanMaterial) -> impl Future<Output = Result<()>>;
}

/// Native test peer, outside the Worker dependency graph.
pub trait HandoffPeer {
    fn public_key(&self, enrollment: &EnrollmentId) -> Result<MachineHandoffPublicKeyWire>;
    fn sealed_challenge(
        &self,
        target: &HarnessMachineTarget,
        begin: &BeginMachineOnboarding,
    ) -> Result<(
        OnboardingChallengeWire,
        SealedHandoffEnvelopeWire,
        ScanMaterial,
    )>;
    fn device_challenge(
        &self,
        target: &HarnessMachineTarget,
        begin: &BeginMachineOnboarding,
    ) -> Result<OnboardingChallengeWire>;
}

pub struct ScanMaterial {
    pub secret: Vec<u8>,
    pub kem: Vec<u8>,
    pub aead: Vec<u8>,
}

pub struct RelayEvidence {
    pub material: ScanMaterial,
    pub replies: Vec<String>,
}

enum Actor {
    Owner,
    Operator,
    Factor(&'static str, i64),
    Gateway,
}

async fn person(f: &impl HarnessAccountsFixture, actor: Actor) -> Result<WebSocket> {
    let organization = f.organization_id()?;
    let now = f.now_seconds();
    let who = if matches!(actor, Actor::Operator) {
        Person::member(organization.as_str(), now)?
    } else {
        Person::witnessing_owner(organization.as_str(), now)?
    };
    let (method, age) = match actor {
        Actor::Factor(method, age) => (method, age),
        Actor::Owner | Actor::Operator | Actor::Gateway => ("passkey", 1),
    };
    let gateway = matches!(actor, Actor::Gateway);
    let route = if gateway {
        LinkRoute::Cli
    } else {
        LinkRoute::Web
    };
    let mut claims = person_link::client_claims(&who, route, now, 250, 300)?;
    let fields = claims.as_object_mut().ok_or("missing person claims")?;
    fields.insert("second_factor_at".into(), json!(now - age));
    fields.insert("second_factor_method".into(), json!(method));
    if gateway {
        fields.insert("token_profile".into(), json!("person-ws-tui-gateway"));
        fields.insert("target_machine_id".into(), json!(f.machine_a()?.machine_id));
    }
    let url = format!(
        "{}/v1/organizations/{}/ws/web",
        f.public_origin(),
        organization.as_str()
    );
    person_link::dial(
        &f.public_client()?,
        &route.sibling(&url)?,
        &person_link::sign_bearer(&claims)?,
    )
    .await
}

async fn install_members(f: &impl HarnessAccountsFixture) -> Result<()> {
    install_owner_and_member_floors(f, 3, 4).await?;
    let mut owner = person(f, Actor::Owner).await?;
    let request = WorkspaceMembershipRequest::AddMember {
        operation_id: uuid_key(0xaa10).parse()?,
        workspace_id: f.workspace_id()?,
        target_person_id: crate::signin_fixtures::MEMBER.parse()?,
        role: WorkspaceRole::WorkspaceOperator,
    };
    let added = membership_call(&mut owner, &f.organization_id()?, request, 0xaa11).await?;
    if !matches!(added, WorkspaceMembershipReply::Member { .. }) {
        return Err(format!("operator membership refused: {added:?}").into());
    }
    Ok(())
}

struct Links {
    machine: WebSocket,
    owner: WebSocket,
    target: HarnessMachineTarget,
    workspace: WorkspaceId,
    replies: Vec<String>,
}

impl Links {
    async fn open(f: &impl HarnessAccountsFixture, run: u32) -> Result<Self> {
        let handle = f.machine_a()?;
        let mut machine = f.connect_machine(&handle.bearer, &[]).await?;
        let target = HarnessMachineTarget {
            organization_id: f.organization_id()?,
            machine_id: handle.machine_id,
            enrollment_id: handle.enrollment_id,
            router_run_id: uuid_key(run).parse()?,
        };
        assert_eq!(
            register_run(&mut machine, &target.organization_id, &target.router_run_id).await?,
            RegisterRunReply::Registered {}
        );
        Ok(Self {
            machine,
            owner: person(f, Actor::Owner).await?,
            target,
            workspace: f.workspace_id()?,
            replies: Vec::new(),
        })
    }

    async fn reopen(self, f: &mut impl HarnessAccountsFixture, run: u32) -> Result<Self> {
        let Self { replies, .. } = self;
        drop(self.machine);
        drop(self.owner);
        f.reopen_store().await?;
        let mut next = Self::open(f, run).await?;
        next.replies = replies;
        Ok(next)
    }

    async fn advertise(&mut self) -> Result<()> {
        announce_mac_calls(
            &mut self.machine,
            vec![
                MacCallKind::ApplyMachineProfilePolicy,
                MacCallKind::BeginMachineOnboarding,
                MacCallKind::SubmitMachineOnboardingEnvelope,
                MacCallKind::CancelMachineOnboarding,
                MacCallKind::SyncWorkspaceExtensions,
            ],
        )
        .await?;
        heartbeat(&mut self.machine).await
    }

    fn serial(&self) -> Result<u32> {
        Ok(0xbc00 + u32::try_from(self.replies.len())?)
    }

    async fn machine<R: CentralLinkRpc<Target = HarnessMachineTarget>>(
        &mut self,
        body: R::Request,
    ) -> Result<R::Reply> {
        let serial = self.serial()?;
        let id = send_person_call(
            &mut self.machine,
            R::request(Envelope {
                target: self.target.clone(),
                body,
            }),
            serial,
        )
        .await?;
        read_answer::<R>(&mut self.machine, id, &self.target, &mut self.replies).await
    }

    async fn owner<R: CentralLinkRpc<Target = OrganizationId>>(
        &mut self,
        body: R::Request,
    ) -> Result<R::Reply> {
        let serial = self.serial()?;
        let target = &self.target.organization_id;
        let id = send_person_call(
            &mut self.owner,
            R::request(Envelope {
                target: target.clone(),
                body,
            }),
            serial,
        )
        .await?;
        read_answer::<R>(&mut self.owner, id, target, &mut self.replies).await
    }

    async fn relay<R: CentralLinkRpc<Target = OrganizationId>>(
        &mut self,
        body: R::Request,
        answer: impl FnOnce(MacCall, &HarnessMachineTarget) -> Result<MacCallReply>,
    ) -> Result<R::Reply> {
        let serial = self.serial()?;
        let org = &self.target.organization_id;
        let id = send_person_call(
            &mut self.owner,
            R::request(Envelope {
                target: org.clone(),
                body,
            }),
            serial,
        )
        .await?;
        let LinkFrame::Data(DataFrame::CallMac {
            correlation_id,
            request,
        }) = receive_frame(&mut self.machine).await?
        else {
            return Err("missing live CallMac".into());
        };
        let reply = answer(*request, &self.target)?;
        send_machine_frame(
            &mut self.machine,
            LinkFrame::Data(DataFrame::MacCallReply {
                correlation_id,
                result: Box::new(TypedCallResult::Answered { reply }),
            }),
        )
        .await?;
        read_answer::<R>(&mut self.owner, id, org, &mut self.replies).await
    }
}

async fn read_answer<R: CentralLinkRpc>(
    socket: &mut WebSocket,
    id: CorrelationId,
    target: &R::Target,
    replies: &mut Vec<String>,
) -> Result<R::Reply>
where
    R::Target: PartialEq,
{
    let Message::Text(text) = person_link::read(socket, "harness RPC answer").await? else {
        return Err("missing harness reply".into());
    };
    let frame = decode_text(&text, FrameDirection::ToRouter)?;
    replies.push(text);
    let LinkFrame::Data(DataFrame::CentralCallReply {
        correlation_id,
        result,
    }) = frame
    else {
        return Err("unexpected frame before harness answer".into());
    };
    assert_eq!(correlation_id, id);
    let TypedCallResult::Answered { reply } = *result else {
        return Err("expected typed harness answer".into());
    };
    let reply = R::take_reply(reply).ok_or("wrong harness reply method")?;
    if &reply.target != target {
        return Err("wrong harness reply target".into());
    }
    Ok(reply.body)
}

async fn count(f: &impl HarnessAccountsFixture, sql: &'static str, workspace: bool) -> Result<i64> {
    let stmt = Statement { sql, args: vec![] };
    let rows = if workspace {
        f.read_workspace(stmt).await?
    } else {
        f.read(stmt).await?
    };
    let [row] = rows.rows.as_slice() else {
        return Err("missing count row".into());
    };
    let [SqlValue::Integer(n)] = row.as_slice() else {
        return Err("invalid count".into());
    };
    Ok(n.get())
}

pub async fn run_harness_accounts(
    f: &mut impl HarnessAccountsFixture,
    peer: &impl HandoffPeer,
    replacement: &impl HandoffPeer,
) -> Result<RelayEvidence> {
    install_members(f).await?;
    let mut links = Box::pin(account_visibility::register_and_reopen(
        f,
        peer,
        replacement,
    ))
    .await?;
    let bundle = Box::pin(authority::check_authority(f, &mut links)).await?;
    let (mut links, material) = Box::pin(onboarding::relay_across_reopen(f, links, peer)).await?;
    Box::pin(onboarding::device_code_erasure(f, &mut links, peer)).await?;
    let replies = Box::pin(projection::sync_and_reopen(f, links, bundle, &material)).await?;
    Ok(RelayEvidence { material, replies })
}
