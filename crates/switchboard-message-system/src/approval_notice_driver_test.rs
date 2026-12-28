#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! `approvals/R51`, `R52`, `R53` at the notice lane's two decisions. The live-link fence admits
//! a notice only for this link's organization, enrollment and machine on the connection that
//! holds registration now, so the Host is never asked about any other. The gate orders Host
//! delivery against shutdown in both orders: shutdown first answers `UnknownCall` with no Host
//! effect; an accepted delivery first keeps `Received` and shutdown waits for it. The Host's
//! answer reaches the wire whole. Ordering is forced with channels, never with time.

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

use central_link_protocol::{
    LinkCallRefusal,
    approval_rpc::{ApprovalNoticeReply, ApprovalNoticeTarget},
};
use futures_util::future::BoxFuture;
use serde_json::json;
use switchboard_central_link::lease_source::WorkLinkEnrollment;
use tokio::sync::oneshot;

use super::{
    ApprovalNoticeDelivery, ApprovalNoticeDeliveryPort, ApprovalRequestId, CentralSessionId,
    NoticeGate, deliver_through_gate, targets_live_link,
};

const ORGANIZATION: &str = "01934a50-1000-7000-8000-000000000001";
const MACHINE: &str = "01934a50-1000-7000-8000-000000000002";
const ENROLLMENT: &str = "01934a50-1000-7000-8000-000000000003";
const OTHER: &str = "01934a50-1000-7000-8000-0000000000aa";
const SESSION: &str = "01934a50-1000-7000-8000-000000000020";
const REQUEST: &str = "01934a50-1000-7000-8000-000000000030";

type Settled = Result<ApprovalNoticeReply, LinkCallRefusal>;

/// The Host: answers from a script, counts every effect, and can hold one delivery open.
struct HostFixture {
    answer: ApprovalNoticeDelivery,
    effects: AtomicUsize,
    seen: Mutex<Vec<(String, String)>>,
    hold: Mutex<Option<(oneshot::Sender<()>, oneshot::Receiver<()>)>>,
}

impl HostFixture {
    fn answering(answer: ApprovalNoticeDelivery) -> Arc<Self> {
        Arc::new(Self {
            answer,
            effects: AtomicUsize::new(0),
            seen: Mutex::new(Vec::new()),
            hold: Mutex::new(None),
        })
    }

    /// The next delivery reports through `entered`, then waits for `release`.
    fn holding(
        answer: ApprovalNoticeDelivery,
    ) -> (Arc<Self>, oneshot::Receiver<()>, oneshot::Sender<()>) {
        let (entered_tx, entered_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel();
        let host = Self::answering(answer);
        *host.hold.lock().unwrap() = Some((entered_tx, release_rx));
        (host, entered_rx, release_tx)
    }

    fn effects(&self) -> usize {
        self.effects.load(Ordering::SeqCst)
    }
}

impl ApprovalNoticeDeliveryPort for HostFixture {
    fn deliver_notice(
        &self,
        session: CentralSessionId,
        request_id: ApprovalRequestId,
    ) -> BoxFuture<'static, ApprovalNoticeDelivery> {
        self.effects.fetch_add(1, Ordering::SeqCst);
        self.seen
            .lock()
            .unwrap()
            .push((session.to_string(), request_id.to_string()));
        let hold = self.hold.lock().unwrap().take();
        let answer = self.answer;
        Box::pin(async move {
            if let Some((entered, release)) = hold {
                let _ = entered.send(());
                let _ = release.await;
            }
            answer
        })
    }
}

fn enrollment() -> WorkLinkEnrollment {
    WorkLinkEnrollment {
        organization_id: ORGANIZATION.to_owned().try_into().unwrap(),
        machine_id: MACHINE.parse().unwrap(),
        enrollment_id: ENROLLMENT.to_owned().try_into().unwrap(),
    }
}

fn target(organization: &str, machine: &str, enrollment: &str) -> ApprovalNoticeTarget {
    serde_json::from_value(json!({
        "organizationId": organization, "machineId": machine,
        "enrollmentId": enrollment, "sessionId": SESSION
    }))
    .unwrap()
}

/// Runs one delivery on a link that stays registered and answers what it settled to.
async fn deliver(gate: &NoticeGate, host: &HostFixture) -> Settled {
    deliver_fenced(gate, host, || true).await
}

/// Runs one delivery whose live-link fence is `still_live` and answers what it settled to.
async fn deliver_fenced(
    gate: &NoticeGate,
    host: &HostFixture,
    still_live: impl FnOnce() -> bool,
) -> Settled {
    let mut settled = None;
    deliver_through_gate(
        gate,
        host,
        SESSION.parse().unwrap(),
        REQUEST.parse().unwrap(),
        still_live,
        |answer| settled = Some(answer),
    )
    .await;
    settled.unwrap()
}

/// The link's registration as the fence reads it: which connection holds it, if any.
type Registration = Arc<Mutex<Option<(u32, WorkLinkEnrollment)>>>;

/// The fence a delivery admitted on connection 1 takes when it runs.
fn fence_on_connection_one(registration: &Registration) -> impl FnOnce() -> bool + 'static {
    let registration = Arc::clone(registration);
    let notice = target(ORGANIZATION, MACHINE, ENROLLMENT);
    move || {
        let live = registration.lock().unwrap().clone();
        targets_live_link(
            &notice,
            &1,
            live.as_ref()
                .map(|(connection, enrollment)| (connection, enrollment)),
        )
    }
}

#[tokio::test]
async fn a_link_withdrawn_or_replaced_before_the_host_handoff_refuses_with_no_host_effect() {
    for replacement in [None, Some((2_u32, enrollment()))] {
        // Arrange: connection 1 held the registration when the notice was admitted, and the
        // delivery waits at the gate.
        let registration: Registration = Arc::new(Mutex::new(Some((1, enrollment()))));
        let host = HostFixture::answering(ApprovalNoticeDelivery::Received);
        let gate = NoticeGate::default();
        let held = gate.0.write().await;
        let delivery = tokio::spawn({
            let gate = gate.clone();
            let host = host.clone();
            let fence = fence_on_connection_one(&registration);
            async move { deliver_fenced(&gate, &host, fence).await }
        });
        tokio::task::yield_now().await;
        assert!(!delivery.is_finished(), "the delivery waits at the gate");

        // Act: the registration is withdrawn or replaced, then the delivery runs.
        (*registration.lock().unwrap()).clone_from(&replacement);
        drop(held);
        let settled = delivery.await.unwrap();

        // Assert
        assert_eq!(
            settled,
            Err(LinkCallRefusal::WrongTarget),
            "{replacement:?}"
        );
        assert_eq!(host.effects(), 0, "the Host was asked: {replacement:?}");
    }
}

#[tokio::test]
async fn a_link_still_registered_at_the_host_handoff_delivers() {
    // Arrange
    let registration: Registration = Arc::new(Mutex::new(Some((1, enrollment()))));
    let host = HostFixture::answering(ApprovalNoticeDelivery::Received);

    // Act
    let settled = deliver_fenced(
        &NoticeGate::default(),
        &host,
        fence_on_connection_one(&registration),
    )
    .await;

    // Assert
    assert_eq!(settled, Ok(ApprovalNoticeReply::Received {}));
    assert_eq!(host.effects(), 1);
}

#[test]
fn only_a_notice_for_this_live_link_passes_the_fence() {
    // Arrange: the link's registration is held by connection 1.
    let live = enrollment();
    let registered = 1_u32;
    let good = target(ORGANIZATION, MACHINE, ENROLLMENT);

    // Act / Assert
    assert!(targets_live_link(&good, &1, Some((&registered, &live))));
    for (notice, arrived_on) in [
        (target(OTHER, MACHINE, ENROLLMENT), 1),
        (target(ORGANIZATION, MACHINE, OTHER), 1),
        (target(ORGANIZATION, OTHER, ENROLLMENT), 1),
        (good.clone(), 2),
    ] {
        assert!(
            !targets_live_link(&notice, &arrived_on, Some((&registered, &live))),
            "{notice:?} on {arrived_on}"
        );
    }
    assert!(
        !targets_live_link(&good, &1, None::<(&u32, &WorkLinkEnrollment)>),
        "no registered link fences everything"
    );
}

#[tokio::test]
async fn the_hosts_answer_reaches_the_wire_whole() {
    for (answer, expected) in [
        (
            ApprovalNoticeDelivery::Received,
            Ok(ApprovalNoticeReply::Received {}),
        ),
        (
            ApprovalNoticeDelivery::NotHere,
            Ok(ApprovalNoticeReply::NotHere {}),
        ),
        (
            ApprovalNoticeDelivery::Failed,
            Err(LinkCallRefusal::CentralFault),
        ),
        (
            ApprovalNoticeDelivery::Kept,
            Err(LinkCallRefusal::CentralFault),
        ),
        (
            ApprovalNoticeDelivery::NotKnown,
            Err(LinkCallRefusal::CentralFault),
        ),
    ] {
        // Arrange
        let host = HostFixture::answering(answer);
        let gate = NoticeGate::default();

        // Act
        let settled = deliver(&gate, &host).await;

        // Assert: the Host saw exactly the Central session and request, once.
        assert_eq!(settled, expected);
        assert_eq!(host.effects(), 1);
        assert_eq!(
            *host.seen.lock().unwrap(),
            [(SESSION.to_owned(), REQUEST.to_owned())]
        );
    }
}

#[tokio::test]
async fn shutdown_that_claims_the_gate_first_refuses_with_no_host_effect() {
    // Arrange
    let host = HostFixture::answering(ApprovalNoticeDelivery::Received);
    let gate = NoticeGate::default();

    // Act: shutdown claims the gate before the notice is delivered.
    gate.shut().await;
    let settled = deliver(&gate, &host).await;

    // Assert
    assert_eq!(settled, Err(LinkCallRefusal::UnknownCall));
    assert_eq!(host.effects(), 0, "host_effects");
}

#[tokio::test]
async fn host_acceptance_that_claims_the_gate_first_keeps_received_through_shutdown() {
    // Arrange: the Host accepts and is held there.
    let (host, entered, release) = HostFixture::holding(ApprovalNoticeDelivery::Received);
    let gate = NoticeGate::default();
    let delivery = tokio::spawn({
        let gate = gate.clone();
        let host = host.clone();
        async move { deliver(&gate, &host).await }
    });
    entered.await.unwrap();

    // Act: shutdown starts while the delivery holds the gate, then the Host settles.
    let shutdown = tokio::spawn({
        let gate = gate.clone();
        async move { gate.shut().await }
    });
    tokio::task::yield_now().await;
    assert!(
        !shutdown.is_finished(),
        "shutdown waits for the accepted delivery"
    );
    release.send(()).unwrap();
    let settled = delivery.await.unwrap();
    shutdown.await.unwrap();

    // Assert: the accepted answer reaches the wire; a notice after shutdown does not.
    assert_eq!(settled, Ok(ApprovalNoticeReply::Received {}));
    assert_eq!(host.effects(), 1, "host_effects");
    let late = HostFixture::answering(ApprovalNoticeDelivery::Received);
    assert_eq!(
        deliver(&gate, &late).await,
        Err(LinkCallRefusal::UnknownCall)
    );
    assert_eq!(late.effects(), 0);
}
