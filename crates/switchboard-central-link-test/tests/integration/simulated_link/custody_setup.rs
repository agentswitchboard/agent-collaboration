//! Start the simulated Mac's custody worker and its observer on the same database.

use super::{
    CentralMailAnswer, CentralMailResult, InboxStore, MACHINE_LINK_FIXTURE_MACHINE,
    MachineFlushJitter, MachineLocalStore, NetworkCustody, ObservedClock, ReplyPayload, SessionRef,
    SimulatedLink, Submission, cadence_request,
};
use crate::custody_journey::KnownDeliverySession;
use central_link_client::ReadyLinkLane;
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::Arc,
};
use switchboard_machine_core_store::MachineLocalOutbox;
use switchboard_message_custody::{
    custody_link::CustodyLink, custody_task::custody_task, outbox_work::OutboxWork,
    recipient_inbox::RecipientInbox,
};
use switchboard_message_system::test_support::RecordCustody;
use tokio::sync::mpsc;

impl NetworkCustody {
    pub(super) async fn start(link: SimulatedLink) -> Self {
        Self::setup(link, |_| ()).await.0
    }

    pub(super) async fn setup<Control>(
        link: SimulatedLink,
        configure_inbox: impl FnOnce(&mut InboxStore) -> Control,
    ) -> (Self, Control) {
        Self::setup_with_custody(link, configure_inbox, |custody| custody).await
    }

    pub(super) async fn setup_with_custody<Control>(
        link: SimulatedLink,
        configure_inbox: impl FnOnce(&mut InboxStore) -> Control,
        configure_custody: impl FnOnce(CustodyLink) -> CustodyLink,
    ) -> (Self, Control) {
        let path = Self::database_path(&link);
        Self::setup_at(link, &path, configure_inbox, configure_custody).await
    }

    pub(super) async fn setup_at<Control>(
        link: SimulatedLink,
        path: &Path,
        configure_inbox: impl FnOnce(&mut InboxStore) -> Control,
        configure_custody: impl FnOnce(CustodyLink) -> CustodyLink,
    ) -> (Self, Control) {
        drop(
            link.lane
                .watch_registered()
                .wait_for(Option::is_some)
                .await
                .unwrap(),
        );
        let (case, inbox_control) =
            Self::start_at(link, path, configure_inbox, configure_custody).await;
        let answer = case.calls.submit(case.caller(), cadence_request(0)).await;
        assert!(
            matches!(
                answer,
                Submission::Answered(ReplyPayload::Mail(CentralMailResult::Done(
                    CentralMailAnswer::NoticeCadenceSet { .. }
                )))
            ),
            "{answer:?}"
        );
        (case, inbox_control)
    }

    pub(super) async fn start_custody<Control>(
        link: SimulatedLink,
        configure_inbox: impl FnOnce(&mut InboxStore) -> Control,
        configure_custody: impl FnOnce(CustodyLink) -> CustodyLink,
    ) -> (Self, Control) {
        let path = Self::database_path(&link);
        Self::start_at(link, &path, configure_inbox, configure_custody).await
    }

    fn database_path(link: &SimulatedLink) -> PathBuf {
        link.central.root_path().join("simulated-custody.sqlite")
    }

    pub(super) fn recipient_session() -> SessionRef {
        let machine_id = MACHINE_LINK_FIXTURE_MACHINE.parse().unwrap();
        SessionRef {
            machine_id,
            session_id: "simulated-custody-session".parse().unwrap(),
        }
    }

    async fn start_at<Control>(
        link: SimulatedLink,
        db_path: &Path,
        configure_inbox: impl FnOnce(&mut InboxStore) -> Control,
        configure_custody: impl FnOnce(CustodyLink) -> CustodyLink,
    ) -> (Self, Control) {
        let session = Self::recipient_session();
        let opened = MachineLocalStore::open(db_path).await.unwrap();
        let inbox = InboxStore::new(MachineLocalStore::open(db_path).await.unwrap());
        let jitter = Arc::new(MachineFlushJitter::new(&session.machine_id));
        let custody_clock = Arc::new(ObservedClock::new(link.clock.clone()));
        let mut recipient_store = InboxStore::new(MachineLocalStore::open(db_path).await.unwrap());
        let inbox_control = configure_inbox(&mut recipient_store);
        let custody = CustodyLink::new(
            Arc::new(link.lane.clone()),
            custody_clock.clone(),
            jitter.clone(),
            OutboxWork::new(
                Box::new(MachineLocalOutbox::new(opened)),
                link.clock.clone(),
            )
            .with_session_proof(
                crate::registered_session_fixture::fixture_custody_proof(&link.central, &session)
                    .await,
            ),
            RecipientInbox::new(
                recipient_store,
                session.machine_id.clone(),
                Arc::new(KnownDeliverySession {
                    session_id: session.session_id.clone(),
                }),
                link.clock.clone(),
            ),
        );
        let (sender, events) = mpsc::unbounded_channel();
        let (calls, custody_group) =
            custody_task(configure_custody(custody), Arc::new(RecordCustody(sender)));
        let case = Self {
            link,
            custody_clock,
            session,
            calls,
            events,
            write_reports: VecDeque::new(),
            receipt_outcomes: VecDeque::new(),
            custody_group,
            jitter,
            inbox,
        };
        (case, inbox_control)
    }
}
