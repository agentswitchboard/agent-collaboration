//! F1 (`sessions/DEL-23`): the daemon's real person link client drives the session read
//! release barrier against this Central. The subscription is `central-person-link-client`'s
//! `PersonTicketAuthoritySubscription`, signed in through the real sign-in relay as the Member,
//! on its own person link for the target machine; its frames go to `switchboard-ticket-
//! authority`'s `TicketAuthorityGate`; reads go through `switchboard-session-read-service`.
//!
//! Journey: the Member's feed for the machine becomes ready and the Member's Central-issued
//! ticket is admitted and read; losing the link cuts a held reply and an idle follow at once; a
//! fresh authenticated subscription resyncs and only a ticket admitted in the new session reads;
//! removing the Member from the workspace cuts both again through the live push. A second
//! journey revokes the signing key during an active follow (F3): the revocation's own wake cuts
//! both, and the daemon's link stays open.

use super::person_link_edges::{NativeEdgeHost, with_host};
use super::support::Result;
use central_person_link_client::PersonTicketAuthoritySubscription;
use central_person_link_client::test_support::fixture_authority::FixturePerson;
use central_person_link_client::test_support::fixture_signin::ApprovalSignIn;
use collaboration_central_conformance::signin_fixtures::person_link::{
    LinkRoute, RouterTicketScene, TicketAuthorityHost, client_link_bearer, open_router_ticket_scene,
};
use collaboration_central_conformance::signin_fixtures::{
    MEMBER, MEMBER_SUBJECT, NOW_SECONDS, ORGANIZATION, POLICY, Person, SESSION,
};
use fleet_signin::ticket_authority::FeedBinding;
use router_clock::{ManualClock, RuntimeClock};
use std::sync::Arc;
use switchboard_session_ports::VerifiedReadPrincipal;
use switchboard_session_read_service::RevocationGate;
use switchboard_session_read_service::test_support::{
    OneSessionReader, PROMPT_TURNS, is_cut, until_cut,
};
use switchboard_ticket_authority::{MacMlDsa65Verifier, TicketAuthorityGate};
use workspace_ids::TicketAuthoritySyncId;

/// Rounds of scheduler turns a feed may take to become ready, or a change to reach the gate.
const ROUNDS: usize = 240;

const MEMBER_PERSON: FixturePerson = FixturePerson {
    organization: ORGANIZATION,
    person: MEMBER,
    subject: MEMBER_SUBJECT,
    policy: POLICY,
    session: SESSION,
};

/// Waits until a feed session other than `previous` is ready on `gate`. A subscription whose
/// link ends first fails with why it ended.
async fn ready_after(
    gate: &TicketAuthorityGate,
    subscription: &mut PersonTicketAuthoritySubscription,
    previous: Option<&TicketAuthoritySyncId>,
) -> Result<TicketAuthoritySyncId> {
    for _ in 0..ROUNDS {
        if let Some(epoch) = gate.ready_epoch().filter(|epoch| Some(epoch) != previous) {
            return Ok(epoch);
        }
        if subscription.has_ended() {
            let end = subscription.ended().await;
            return Err(
                format!("the daemon's link ended before its feed was ready: {end:?}").into(),
            );
        }
        for _ in 0..PROMPT_TURNS {
            tokio::task::yield_now().await;
        }
    }
    Err("the daemon's feed never became ready".into())
}

async fn admit(
    scene: &RouterTicketScene,
    gate: &TicketAuthorityGate,
) -> Result<VerifiedReadPrincipal> {
    let binding = FeedBinding::daemon(&scene.organization, &scene.member, &scene.machine_id)?;
    Ok(gate
        .admit(&binding, scene.ticket.as_bytes(), &MacMlDsa65Verifier)
        .await
        .map_err(|refusal| format!("the ticket was not admitted: {refusal:?}"))?
        .principal)
}

/// The daemon's ticket authority gate, a reader over one session log, and the Member signed in
/// through the real sign-in relay.
struct DaemonReads {
    gate: Arc<TicketAuthorityGate>,
    reader: OneSessionReader,
    signin: ApprovalSignIn,
    _folder: tempfile::TempDir,
}

impl DaemonReads {
    async fn open(scene: &RouterTicketScene) -> Result<Self> {
        let clock = Arc::new(ManualClock::new(
            chrono::DateTime::from_timestamp(NOW_SECONDS, 0).ok_or("scene time")?,
        ));
        let runtime_clock = Arc::clone(&clock) as Arc<dyn RuntimeClock>;
        let gate = Arc::new(TicketAuthorityGate::new(
            Arc::new(RevocationGate::new(Arc::clone(&runtime_clock))),
            Arc::clone(&runtime_clock),
        ));
        let folder = tempfile::tempdir()?;
        let reader = OneSessionReader::open(
            folder.path(),
            scene.machine_id.clone(),
            &scene.workspace,
            Arc::clone(gate.gate()),
            Arc::clone(&runtime_clock),
        )
        .await?;
        let central_origin = scene
            .machine_link_url
            .split("/v1/")
            .next()
            .ok_or("the machine link has no origin")?
            .to_owned();
        let signin = ApprovalSignIn::start(
            Arc::clone(&runtime_clock),
            central_origin,
            MEMBER_PERSON,
            |now, _| {
                Person::member(ORGANIZATION, now)
                    .and_then(|member| client_link_bearer(&member, LinkRoute::Cli, now, 300, 600))
                    .unwrap_or_default()
            },
        )
        .await;
        Ok(Self {
            gate,
            reader,
            signin,
            _folder: folder,
        })
    }
}

async fn daemon_ticket_reads(mut scene: RouterTicketScene) -> Result<()> {
    let DaemonReads {
        gate,
        reader,
        signin,
        _folder,
    } = DaemonReads::open(&scene).await?;
    let client = signin.client();
    let subscribe =
        async |gate: &Arc<TicketAuthorityGate>| -> Result<PersonTicketAuthoritySubscription> {
            Ok(client
                .subscribe_ticket_authority(scene.machine_id.clone(), Arc::clone(gate) as _)
                .await?)
        };

    // Ready, then admitted and read.
    let mut subscription = subscribe(&gate).await?;
    let first_epoch = ready_after(&gate, &mut subscription, None).await?;
    if subscription.sync_id() != &first_epoch {
        return Err("the ready session is not the one the subscription opened".into());
    }
    let principal = admit(&scene, &gate).await?;
    if !reader.reads(&principal).await? {
        return Err("a ticket admitted against the daemon's ready feed did not read".into());
    }

    // Losing the link cuts a held reply and an idle follow at once.
    let mut subscription = Some(subscription);
    reader
        .expect_cut(
            &principal,
            async || {
                drop(subscription.take());
                // Fenced the instant the drop returns, before anything yields to the
                // reading task's cancellation (R2-1).
                if gate.ready_epoch().is_some() || !is_cut(gate.gate(), &principal) {
                    return Err("the gate still released a read after the subscription was \
                                dropped"
                        .into());
                }
                until_cut(gate.gate(), &principal, ROUNDS).await
            },
            "daemon link loss",
        )
        .await?;
    if gate.ready_epoch().is_some() || reader.reads(&principal).await? {
        return Err("reads continued with no daemon link".into());
    }

    // A fresh authenticated subscription resyncs; only a ticket admitted in it reads.
    let mut subscription = subscribe(&gate).await?;
    let second_epoch = ready_after(&gate, &mut subscription, Some(&first_epoch)).await?;
    if reader.reads(&principal).await? {
        return Err(
            format!("a read admitted in {first_epoch} was released in {second_epoch}").into(),
        );
    }
    let readmitted = admit(&scene, &gate).await?;
    if !reader.reads(&readmitted).await? {
        return Err("the ticket re-admitted after the resync did not read".into());
    }

    // Central removes the Member: the daemon's live push cuts a held reply and an idle follow.
    reader
        .expect_cut(
            &readmitted,
            async || {
                scene
                    .remove_member()
                    .await
                    .map_err(|error| error.to_string())?;
                until_cut(gate.gate(), &readmitted, ROUNDS).await
            },
            "membership removal",
        )
        .await?;
    if admit(&scene, &gate).await.is_ok() {
        return Err("the removed Member's ticket was admitted again".into());
    }
    drop(subscription);
    drop(client);
    signin.close().await;
    Ok(())
}

/// An emergency revocation of the signing key during an active follow: Central commits it and
/// sends its own wake, and the daemon's live push alone cuts a held reply and an idle follow.
async fn daemon_key_revocation(host: &NativeEdgeHost, scene: RouterTicketScene) -> Result<()> {
    let DaemonReads {
        gate,
        reader,
        signin,
        _folder,
    } = DaemonReads::open(&scene).await?;
    let client = signin.client();
    let mut subscription = client
        .subscribe_ticket_authority(scene.machine_id.clone(), Arc::clone(&gate) as _)
        .await?;
    ready_after(&gate, &mut subscription, None).await?;
    let principal = admit(&scene, &gate).await?;
    if !reader.reads(&principal).await? {
        return Err("a ticket admitted against the daemon's ready feed did not read".into());
    }
    reader
        .expect_cut(
            &principal,
            async || {
                host.revoke_ticket_signing_key(&scene.kid)
                    .await
                    .map_err(|error| error.to_string())?;
                host.wake_ticket_feeds()
                    .await
                    .map_err(|error| error.to_string())?;
                until_cut(gate.gate(), &principal, ROUNDS).await
            },
            "emergency key revocation",
        )
        .await?;
    if admit(&scene, &gate).await.is_ok() {
        return Err("a ticket signed by the revoked key was admitted again".into());
    }
    if subscription.has_ended() {
        return Err("the revocation ended the daemon's link instead of pushing it".into());
    }
    drop(subscription);
    drop(client);
    signin.close().await;
    Ok(())
}

#[tokio::test]
async fn native_daemon_person_link_drives_the_read_release_barrier() -> Result {
    with_host(async |host| {
        let scene = open_router_ticket_scene(host).await?;
        daemon_ticket_reads(scene).await
    })
    .await
}

#[tokio::test]
async fn native_daemon_emergency_key_revocation_cuts_an_active_follow() -> Result {
    with_host(async |host| {
        let scene = open_router_ticket_scene(host).await?;
        daemon_key_revocation(host, scene).await
    })
    .await
}
