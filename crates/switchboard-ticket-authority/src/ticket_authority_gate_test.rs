use std::sync::{Arc, Mutex};

use aws_lc_rs::signature::{KeyPair, ML_DSA_65_SIGNING, PqdsaKeyPair};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use central_link_protocol::ticket_authority_feed::{
    AuthorityDelta, AuthorityFloor, PublishedKeyState, PublishedTicketKey, RevocationPush,
    RevocationSyncChunk, RevocationSyncReady, TicketAuthorityFeedFrame, TicketAuthorityRefusal,
    TicketAuthorityRefused,
};
use fleet_signin::ticket_authority::{FeedBinding, TicketAdmissionRefusal, ticket_id_bytes};
use router_clock::{ManualClock, RuntimeClock};
use switchboard_central_link::ticket_authority_lane::TicketAuthoritySink;
use switchboard_session_read_service::{ReleaseFence, RevocationGate};
use workspace_capability_ticket::{
    MachineId, OrganizationId, PersonId, TicketBody, TicketId, TicketKeyId, WorkspaceGrant,
    WorkspaceId as TicketWorkspaceId, WorkspacePermissions,
};
use workspace_ids::TicketAuthoritySyncId;

use super::{AuthorityChange, AuthorityObserver, TicketAuthorityGate};
use crate::MacMlDsa65Verifier;

const ORGANIZATION: &str = "019f0000-0000-7000-8000-00000000c001";
const PERSON: &str = "019f0000-0000-7000-8000-00000000c002";
const MACHINE: &str = "019f0000-0000-7000-8000-00000000c003";
const WORKSPACE_A: &str = "019f0000-0000-7000-8000-00000000c004";
const WORKSPACE_B: &str = "019f0000-0000-7000-8000-00000000c005";
const KID: &str = "019f0000-0000-7000-8000-00000000c006";
const TICKET: &str = "019f0000-0000-7000-8000-00000000c007";
const FIRST_SYNC: &str = "019f0000-0000-7000-8000-00000000c008";
const SECOND_SYNC: &str = "019f0000-0000-7000-8000-00000000c009";
/// 2027-01-15T08:00:00Z.
const NOW_MS: u64 = 1_800_000_000_000;

fn bytes(text: &str) -> [u8; 16] {
    ticket_id_bytes(text).unwrap()
}

fn key_pair() -> PqdsaKeyPair {
    PqdsaKeyPair::from_seed(&ML_DSA_65_SIGNING, &[11_u8; 32]).unwrap()
}

/// A ticket for both workspaces at epoch 1 and generation 1, under revisions 1.
fn signed_ticket() -> String {
    let grant = |workspace: &str| WorkspaceGrant {
        workspace_id: TicketWorkspaceId::from_bytes(bytes(workspace)).unwrap(),
        permissions: WorkspacePermissions::Read,
        workspace_auth_epoch: 1,
        allowance_generation: 1,
    };
    let body = TicketBody::try_new(
        TicketKeyId::from_bytes(bytes(KID)).unwrap(),
        TicketId::from_bytes(bytes(TICKET)).unwrap(),
        OrganizationId::from_bytes(bytes(ORGANIZATION)).unwrap(),
        PersonId::from_bytes(bytes(PERSON)).unwrap(),
        MachineId::from_bytes(bytes(MACHINE)).unwrap(),
        NOW_MS - 1_000,
        NOW_MS + 299_000,
        1,
        1,
        vec![grant(WORKSPACE_A), grant(WORKSPACE_B)],
    )
    .unwrap();
    let mut signature = [0_u8; 3_309];
    key_pair()
        .sign(&body.signed_message(), &mut signature)
        .unwrap();
    body.encode_signed_token(&signature)
}

fn sync(text: &str) -> TicketAuthoritySyncId {
    text.parse().unwrap()
}

fn membership(workspace: &str, epoch: u64, reads: bool) -> AuthorityFloor {
    AuthorityFloor::Membership {
        person_id: PERSON.parse().unwrap(),
        workspace_id: workspace.parse().unwrap(),
        workspace_auth_epoch: epoch,
        reads_sessions: reads,
    }
}

fn snapshot(sync_id: &TicketAuthoritySyncId) -> TicketAuthorityFeedFrame {
    let allowed = |workspace: &str| AuthorityFloor::Allowance {
        workspace_id: workspace.parse().unwrap(),
        allowance_generation: 1,
        active: true,
    };
    TicketAuthorityFeedFrame::SyncChunk(RevocationSyncChunk {
        sync_id: sync_id.clone(),
        snapshot_seq: 1,
        chunk_index: 0,
        is_last_chunk: true,
        ticket_keys: vec![PublishedTicketKey {
            kid: KID.parse().unwrap(),
            lifecycle: PublishedKeyState::Active,
            public_key: URL_SAFE_NO_PAD.encode(key_pair().public_key().as_ref()),
        }],
        floors: vec![
            AuthorityFloor::Organization {
                revision: 1,
                admits: true,
            },
            AuthorityFloor::Person {
                person_id: PERSON.parse().unwrap(),
                revision: 1,
                admits: true,
            },
            membership(WORKSPACE_A, 1, true),
            membership(WORKSPACE_B, 1, true),
            allowed(WORKSPACE_A),
            allowed(WORKSPACE_B),
        ],
    })
}

fn ready(sync_id: &TicketAuthoritySyncId) -> TicketAuthorityFeedFrame {
    TicketAuthorityFeedFrame::Ready(RevocationSyncReady {
        sync_id: sync_id.clone(),
        last_stream_seq: 0,
        ready_durable_seq: 1,
    })
}

fn push(
    sync_id: &TicketAuthoritySyncId,
    stream_seq: u64,
    delta: AuthorityDelta,
) -> TicketAuthorityFeedFrame {
    TicketAuthorityFeedFrame::Push(RevocationPush {
        sync_id: sync_id.clone(),
        stream_seq,
        delta,
    })
}

fn receiver() -> TicketAuthorityGate {
    let clock: Arc<dyn RuntimeClock> = Arc::new(ManualClock::new(
        chrono::DateTime::from_timestamp_millis(i64::try_from(NOW_MS).unwrap()).unwrap(),
    ));
    TicketAuthorityGate::new(Arc::new(RevocationGate::new(Arc::clone(&clock))), clock)
}

/// A session opened, snapshotted and ready.
fn synced(receiver: &TicketAuthorityGate, sync_id: &TicketAuthoritySyncId) {
    receiver.begin(sync_id.clone());
    assert!(receiver.receive(snapshot(sync_id)));
    assert!(receiver.receive(ready(sync_id)));
}

#[derive(Debug, Eq, PartialEq)]
enum ObservedChange {
    Unavailable,
    Ready {
        durable_seq: u64,
        floors: Vec<AuthorityFloor>,
        has_signing_key: bool,
    },
    Push(AuthorityDelta),
}

#[derive(Default)]
struct RecordingObserver(Mutex<Vec<ObservedChange>>);

impl AuthorityObserver for RecordingObserver {
    fn observe(&self, change: AuthorityChange<'_>) {
        let event = match change {
            AuthorityChange::Unavailable => ObservedChange::Unavailable,
            AuthorityChange::Ready { table, durable_seq } => ObservedChange::Ready {
                durable_seq,
                floors: table.floors().collect(),
                has_signing_key: table.publishes_key(&KID.parse().unwrap()),
            },
            AuthorityChange::Push(delta) => ObservedChange::Push(delta.clone()),
        };
        self.0.lock().unwrap().push(event);
    }
}

impl RecordingObserver {
    fn take(&self) -> Vec<ObservedChange> {
        std::mem::take(&mut *self.0.lock().unwrap())
    }
}

#[test]
fn with_observer_reports_applied_changes_and_fences_but_ignores_stale_pushes() {
    let observer = Arc::new(RecordingObserver::default());
    let gate = receiver().with_observer(observer.clone());
    let (first, second) = (sync(FIRST_SYNC), sync(SECOND_SYNC));
    let delta = AuthorityDelta::Floor {
        floor: membership(WORKSPACE_A, 2, false),
    };
    assert_eq!(observer.take(), [ObservedChange::Unavailable]);

    gate.begin(first.clone());
    assert_eq!(observer.take(), [ObservedChange::Unavailable]);
    assert!(gate.receive(snapshot(&first)));
    assert!(observer.take().is_empty());
    assert!(gate.receive(ready(&first)));
    let [
        ObservedChange::Ready {
            durable_seq,
            floors,
            has_signing_key,
        },
    ] = &*observer.take()
    else {
        panic!("expected a single ready snapshot");
    };
    assert_eq!(*durable_seq, 1);
    assert!(floors.contains(&membership(WORKSPACE_A, 1, true)));
    assert!(*has_signing_key);

    assert!(gate.receive(push(&first, 1, delta.clone())));
    assert_eq!(observer.take(), [ObservedChange::Push(delta.clone())]);
    assert!(gate.receive(push(&second, 2, delta.clone())));
    assert!(observer.take().is_empty());
    gate.link_lost();
    assert_eq!(observer.take(), [ObservedChange::Unavailable]);

    gate.begin(second.clone());
    assert_eq!(observer.take(), [ObservedChange::Unavailable]);
    assert!(
        !gate.receive(TicketAuthorityFeedFrame::Refused(TicketAuthorityRefused {
            sync_id: second,
            reason: TicketAuthorityRefusal::Unavailable {},
        }))
    );
    assert_eq!(observer.take(), [ObservedChange::Unavailable]);

    let third = sync("019f0000-0000-7000-8000-00000000c00a");
    synced(&gate, &third);
    assert!(matches!(
        observer.take().as_slice(),
        [ObservedChange::Unavailable, ObservedChange::Ready { .. }]
    ));
    assert!(!gate.receive(push(&third, 2, delta)), "a gap forces resync");
    assert_eq!(observer.take(), [ObservedChange::Unavailable]);
}

fn router() -> FeedBinding {
    FeedBinding::router(ORGANIZATION, &MACHINE.parse().unwrap()).unwrap()
}

/// Admits the ticket and returns the fence the read service would release it under.
fn admitted(receiver: &TicketAuthorityGate) -> Result<ReleaseFence, TicketAdmissionRefusal> {
    let (binding, token) = (router(), signed_ticket());
    let admission = receiver.admit(&binding, token.as_bytes(), &MacMlDsa65Verifier);
    let admitted = futures_util::FutureExt::now_or_never(admission).unwrap()?;
    let fence = admitted.principal.revocation_fence();
    Ok(ReleaseFence {
        session: None,
        person_id: fence.person_id,
        ticket: fence.ticket,
        workspaces: fence.workspaces,
    })
}

fn releases(receiver: &TicketAuthorityGate, fence: &ReleaseFence) -> bool {
    receiver.gate().release_now(fence, ()).is_ok()
}

/// Before any session is ready nothing is admitted and nothing under a workspace is released;
/// a ready session admits the ticket and the gate releases its reads.
#[test]
fn the_gate_is_fenced_until_a_session_is_ready_then_releases_what_it_admitted() {
    let receiver = receiver();
    assert_eq!(
        admitted(&receiver),
        Err(TicketAdmissionRefusal::AuthorityUnavailable)
    );
    receiver.begin(sync(FIRST_SYNC));
    assert!(receiver.receive(snapshot(&sync(FIRST_SYNC))));
    assert_eq!(
        admitted(&receiver),
        Err(TicketAdmissionRefusal::AuthorityUnavailable),
        "a snapshot without Ready admits nothing"
    );
    assert!(receiver.receive(ready(&sync(FIRST_SYNC))));
    assert_eq!(receiver.ready_epoch(), Some(sync(FIRST_SYNC)));
    let fence = admitted(&receiver).unwrap();
    assert!(releases(&receiver, &fence));
}

/// Every live push the feed applies reaches the gate under the same lock: an emergency key
/// revocation and a workspace epoch advance each cut a read admitted before them.
///
/// Wrong-build falsifier: a bridge that applied pushes to the feed only would keep releasing.
#[test]
fn live_pushes_cut_an_admitted_read_at_the_gate() {
    let first = sync(FIRST_SYNC);

    let revoked = receiver();
    synced(&revoked, &first);
    let fence = admitted(&revoked).unwrap();
    assert!(revoked.receive(push(
        &first,
        1,
        AuthorityDelta::TicketKeyRevoked {
            kid: KID.parse().unwrap()
        }
    )));
    assert!(!releases(&revoked, &fence), "the signing key was revoked");

    let demoted = receiver();
    synced(&demoted, &first);
    let fence = admitted(&demoted).unwrap();
    assert!(demoted.receive(push(
        &first,
        1,
        AuthorityDelta::Floor {
            floor: membership(WORKSPACE_A, 2, true)
        }
    )));
    assert!(!releases(&demoted, &fence), "workspace A's epoch advanced");
}

/// A link loss, a gap and a refusal each fence the gate at once; a fresh session restores
/// reads only for a ticket admitted in it, never for one admitted in the session before.
#[test]
fn a_loss_or_a_gap_fences_and_only_a_fresh_session_restores_reads() {
    let (first, second) = (sync(FIRST_SYNC), sync(SECOND_SYNC));
    let receiver = receiver();
    synced(&receiver, &first);
    let before = admitted(&receiver).unwrap();

    receiver.link_lost();
    assert!(!releases(&receiver, &before), "the link was lost");
    assert_eq!(
        admitted(&receiver),
        Err(TicketAdmissionRefusal::AuthorityUnavailable)
    );

    synced(&receiver, &second);
    assert!(
        !releases(&receiver, &before),
        "admitted in the old session, equal floors notwithstanding"
    );
    let after = admitted(&receiver).unwrap();
    assert!(
        releases(&receiver, &after),
        "re-admitted in the fresh session"
    );

    assert!(
        !receiver.receive(push(
            &second,
            2,
            AuthorityDelta::Floor {
                floor: membership(WORKSPACE_B, 2, true)
            }
        )),
        "a push that skips a stream sequence ends the session"
    );
    assert!(!releases(&receiver, &after), "the gap fenced the gate");
}

/// Central refusing a new connection's session (no ticket custody, say) leaves the gate fenced:
/// the link keeps the connection, but nothing is admitted or released until a later session is
/// ready, and a stray snapshot and Ready for the refused session never make it ready.
#[test]
fn a_refused_session_keeps_the_gate_fenced_until_a_later_session_is_ready() {
    let (first, second) = (sync(FIRST_SYNC), sync(SECOND_SYNC));
    let receiver = receiver();
    synced(&receiver, &first);
    let before = admitted(&receiver).unwrap();

    receiver.begin(second.clone());
    assert!(
        !receiver.receive(TicketAuthorityFeedFrame::Refused(TicketAuthorityRefused {
            sync_id: second.clone(),
            reason: TicketAuthorityRefusal::Unavailable {},
        })),
        "a refused session cannot continue"
    );
    receiver.receive(snapshot(&second));
    receiver.receive(ready(&second));
    assert_eq!(receiver.ready_epoch(), None);
    assert!(!releases(&receiver, &before), "the refusal fenced the gate");
    assert_eq!(
        admitted(&receiver),
        Err(TicketAdmissionRefusal::AuthorityUnavailable)
    );
}
