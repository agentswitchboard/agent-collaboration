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
//! both, and the daemon's link stays open. A third runs the real Router and daemon receivers
//! side by side through a delayed key stage: a ticket under a key whose publication is held is
//! refused as unknown by both, and admitted and read by both once the publication arrives.

use super::person_link_edges::{NativeEdgeHost, with_host};
use super::router_ticket_reads::{RouterLink, RouterReads};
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
use fleet_signin::ticket_authority::{AdmittedTicket, FeedBinding, TicketAdmissionRefusal};
use router_clock::{ManualClock, RuntimeClock};
use std::sync::Arc;
use switchboard_session_ports::VerifiedReadPrincipal;
use switchboard_session_read_service::RevocationGate;
use switchboard_session_read_service::test_support::{
    OneSessionReader, PROMPT_TURNS, is_cut, until_cut,
};
use switchboard_ticket_authority::{MacMlDsa65Verifier, TicketAuthorityGate};
use workspace_capability_ticket::TicketVerificationError;
use workspace_ids::TicketAuthoritySyncId;

mod staged_snapshot;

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

/// One real receiver under test: its gate, the binding it admits under, and its reader.
struct Receiver<'reads> {
    label: &'static str,
    gate: &'reads TicketAuthorityGate,
    binding: FeedBinding,
    reader: &'reads OneSessionReader,
}

impl Receiver<'_> {
    async fn admit(
        &self,
        token: &str,
    ) -> std::result::Result<AdmittedTicket, TicketAdmissionRefusal> {
        self.gate
            .admit(&self.binding, token.as_bytes(), &MacMlDsa65Verifier)
            .await
    }

    /// Admits `token` and reads under it.
    async fn reads_under(&self, token: &str, what: &str) -> Result<()> {
        let admitted = self
            .admit(token)
            .await
            .map_err(|refusal| format!("{}: {what} was refused: {refusal:?}", self.label))?;
        if !self.reader.reads(&admitted.principal).await? {
            return Err(format!("{}: {what} was admitted but did not read", self.label).into());
        }
        Ok(())
    }

    /// Waits for the receiver to apply what lets it admit `token`, then reads under it.
    async fn reads_once_applied(&self, token: &str, what: &str) -> Result<()> {
        for _ in 0..ROUNDS {
            if self.admit(token).await.is_ok() {
                return self.reads_under(token, what).await;
            }
            for _ in 0..PROMPT_TURNS {
                tokio::task::yield_now().await;
            }
        }
        Err(format!(
            "{}: {what} was never admitted: {:?}",
            self.label,
            self.admit(token).await
        )
        .into())
    }
}

/// PQ contract §5, the delayed-stage case, on the real Router and daemon receivers. Both are
/// ready on the first key. A second key is staged and activated, each step's post-commit wake
/// held, and the Member is issued a ticket under it: neither receiver has the second key's
/// publication, so both refuse that ticket as signed by an unknown key while the first key's
/// ticket still reads. Once the held wakes are let through, both receivers apply the
/// publication and admit and read under the very same ticket.
async fn delayed_staged_key(host: &NativeEdgeHost, scene: RouterTicketScene) -> Result<()> {
    let router = RouterReads::open(&scene).await?;
    let mut link = RouterLink::start(&scene, &router.gate, &router.clock);
    link.ready_after(&router.gate, None, &router.clock).await?;
    let daemon = DaemonReads::open(&scene).await?;
    let client = daemon.signin.client();
    let mut subscription = client
        .subscribe_ticket_authority(scene.machine_id.clone(), Arc::clone(&daemon.gate) as _)
        .await?;
    ready_after(&daemon.gate, &mut subscription, None).await?;
    let receivers = [
        Receiver {
            label: "the Router",
            gate: &router.gate,
            binding: FeedBinding::router(&scene.organization, &scene.machine_id)?,
            reader: &router.reader,
        },
        Receiver {
            label: "the daemon",
            gate: &daemon.gate,
            binding: FeedBinding::daemon(&scene.organization, &scene.member, &scene.machine_id)?,
            reader: &daemon.reader,
        },
    ];
    for receiver in &receivers {
        receiver
            .reads_under(&scene.ticket, "the first key's ticket")
            .await?;
    }

    // Every wake held: the second key is staged and activated, each step sending the wake a
    // lifecycle step sends, and the key signs the Member's ticket.
    host.hold_ticket_feed_wakes().await?;
    let second_kid = host.stage_ticket_signing_key().await?;
    host.wake_ticket_feeds().await?;
    host.activate_staged_ticket_signing_key(&second_kid).await?;
    host.wake_ticket_feeds().await?;
    let second = scene.issue_member_ticket(host, 21).await?;
    if second.kid.as_str() != second_kid {
        return Err(format!("the ticket was signed by {}, not {second_kid}", second.kid).into());
    }

    // Both receivers get the turns any live push is given to reach them; with the wake held,
    // nothing arrives. Before either has the publication: an unknown key, while the first key
    // reads.
    for _ in 0..ROUNDS * PROMPT_TURNS {
        tokio::task::yield_now().await;
    }
    for receiver in &receivers {
        let refused = receiver.admit(&second.token).await;
        if refused.as_ref().err()
            != Some(&TicketAdmissionRefusal::Ticket(
                TicketVerificationError::UnknownKeyId,
            ))
        {
            return Err(format!(
                "{} did not refuse the unpublished key as unknown: {:?}",
                receiver.label,
                refused.map(|admitted| admitted.principal)
            )
            .into());
        }
        receiver
            .reads_under(
                &scene.ticket,
                "the first key's ticket while the second is held",
            )
            .await?;
    }

    // Releasing the held wakes alone delivers the publication to both.
    host.release_ticket_feed_wakes().await?;
    for receiver in &receivers {
        receiver
            .reads_once_applied(&second.token, "the second key's ticket")
            .await?;
    }

    drop(subscription);
    drop(client);
    daemon.signin.close().await;
    link.stop().await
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
async fn native_router_and_daemon_reject_unknown_staged_key_until_held_wake_delivers_it() -> Result
{
    with_host(async |host| {
        let scene = open_router_ticket_scene(host).await?;
        delayed_staged_key(host, scene).await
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
