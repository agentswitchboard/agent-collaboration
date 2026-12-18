//! Observe the order in which real transition effects release owned values.
use super::super::RestoreReceiptStage;
use super::matrix_tests::Fixture;
use super::*;
use crate::opening::opening_test_adapter::{TestOpenedSession, TestOpening, TestRestoreSignal};
use crate::opening::{
    LifecycleRoute, OpeningEffects, StepFaultReport, opening_test_adapter::OrderWitness,
};
use switchboard_harness_contracts::RestoreVia;
use tokio::sync::oneshot;

struct RecordRetirement {
    order: OrderWitness,
    route: LifecycleRoute,
    instance: OpeningInstance,
}

impl OpeningEffects for RecordRetirement {
    fn retire_opening_route(&self, route: &LifecycleRoute, instance: &OpeningInstance) {
        assert!(self.route.is_same_as(route));
        assert!(self.instance.is_same_as(instance));
        self.order.record("retire route");
    }

    fn report_step_fault(&self, _: &StepFaultReport) {
        panic!("the declared restore and close effects should agree with their steps");
    }
}

#[tokio::test]
async fn resolving_restore_retires_before_sending_the_decision() {
    let fixture = Fixture::new();
    let instance = OpeningInstance::default();
    let order = OrderWitness::default();
    let (send, mut receive) = oneshot::channel();
    let state = OpeningState::RouteLost {
        run: fixture.run.clone(),
        receipt: LostReceipt::Open(RestoreReceiptStage::AwaitingPeer),
    };
    let command = Command::RestoreProgress(
        RestoreMilestone::held(
            TestOpenedSession::ordered(order.clone(), "drop milestone"),
            None,
            None,
            false,
        ),
        Some(TestRestoreSignal::ordered(send, order.clone())),
    );
    let Ok((_, effect @ Effect::DiscardAfter(_, _))) =
        step::<TestOpening>(state, command, &instance, false)
    else {
        panic!("the real late restore must resolve with a retiring release");
    };

    let Effect::DiscardAfter(_, next) = &effect else {
        panic!("the late milestone must be held until the effect runs");
    };
    assert!(matches!(
        next.as_ref(),
        Effect::ResolveRestore {
            release: Some(_),
            ..
        }
    ));
    assert!(effect.finish(&RecordRetirement {
        order: order.clone(),
        route: fixture.run.route,
        instance
    }));
    order.assert_order(&["drop milestone", "retire route", "send decision"]);
    assert!(matches!(
        receive.try_recv(),
        Ok(RestoreDecision::LocallyUnavailable(RestoreVia::Resume))
    ));
}

#[tokio::test]
async fn deferred_restore_drops_its_milestone_then_signals_then_retires() {
    let fixture = Fixture::new();
    let instance = OpeningInstance::default();
    let order = OrderWitness::default();
    let (send, mut receive) = oneshot::channel();
    let milestone = RestoreMilestone::held(
        TestOpenedSession::ordered(order.clone(), "drop milestone"),
        None,
        None,
        true,
    );
    let state = OpeningState::OfferingClose {
        origin: Box::new(OpeningState::AwaitingRestore(fixture.run.clone())),
        attempt: fixture.close.attempt,
        offer: OpeningOffer::default(),
        deferred: Some(DeferredRestore {
            milestone,
            outcome: TestRestoreSignal::ordered(send, order.clone()),
        }),
    };
    let command = Command::RouteRemoved(fixture.run.route.clone());
    let Ok((_, effect @ Effect::ResolveDeferredRestore { .. })) =
        step::<TestOpening>(state, command, &instance, false)
    else {
        panic!("the real route loss must settle the restore deferred under close");
    };

    assert!(effect.finish(&RecordRetirement {
        order: order.clone(),
        route: fixture.run.route,
        instance
    }));
    order.assert_order(&["drop milestone", "send decision", "retire route"]);
    assert!(matches!(
        receive.try_recv(),
        Ok(RestoreDecision::LocallyUnavailable(_))
    ));
}

#[tokio::test]
async fn confirmed_close_drops_the_held_origin_before_sending_superseded() {
    let fixture = Fixture::new();
    let instance = OpeningInstance::default();
    let order = OrderWitness::default();
    let (send, mut receive) = oneshot::channel();
    let origin = OpeningState::PublishingReplay(RoutedRestore {
        run: fixture.run.clone(),
        held: Box::new(HeldRestore {
            session: Box::new(TestOpenedSession::ordered(order.clone(), "drop origin")),
            accepted_mode_fallback: None,
            skills: None,
            setters: Vec::new(),
        }),
    });
    let state = OpeningState::OfferingClose {
        origin: Box::new(origin),
        attempt: fixture.close.attempt,
        offer: OpeningOffer::default(),
        deferred: Some(DeferredRestore {
            milestone: RestoreMilestone::ReplayAdmitted,
            outcome: TestRestoreSignal::ordered(send, order.clone()),
        }),
    };
    let Ok((_, effect @ Effect::CloseConfirmed(..))) = step::<TestOpening>(
        state,
        Command::CloseOffered(fixture.close, true),
        &instance,
        true,
    ) else {
        panic!("the real close confirmation must hold a non-retiring release");
    };

    assert!(effect.finish(&RecordRetirement {
        order: order.clone(),
        route: fixture.run.route,
        instance
    }));
    order.assert_order(&["drop origin", "send decision"]);
    assert!(matches!(
        receive.try_recv(),
        Ok(RestoreDecision::Superseded)
    ));
}

#[test]
fn undeclared_outcome_fences_both_routes_before_releasing_the_fault() {
    let previous = Fixture::new().run;
    let rejected = Fixture::new().run;
    let offer = OpeningOffer::default();
    let instance = OpeningInstance::default();
    let (stored, effect) = DeclaredOutcome {
        phase: OpeningPhase::QueuedRestore,
        edge: Edge::WriterAccepted,
        declared: OpeningPhase::AwaitingRestore,
        instance: &instance,
        previous_run: Some(previous.clone()),
        previous_offer: Some(offer.clone()),
    }
    .validate::<TestOpening>(Some(OpeningState::Active(rejected.clone())), Effect::None);
    assert!(stored.is_none());
    assert!(matches!(effect, Effect::Fault(_)));
    assert!(!previous.route.is_removed() && !rejected.route.is_removed());

    effect.fence();

    assert!(previous.route.is_removed());
    assert!(rejected.route.is_removed());
    assert!(!offer.take());
    assert!(!previous.stopped.is_cancelled() && !rejected.stopped.is_cancelled());
}

#[test]
fn release_before_fences_its_continuation_before_disposing_the_prior_effect() {
    let fixture = Fixture::new();
    let instance = OpeningInstance::default();
    let Ok((None, release @ Effect::Release(_))) = step::<TestOpening>(
        OpeningState::Active(fixture.run.clone()),
        Command::Retire,
        &instance,
        false,
    ) else {
        panic!("retire must release the active run")
    };
    // Rollback currently constructs ReleaseBefore only with a non-retiring
    // continuation. Exercise the wrapper's recursion independently.
    let effect = Effect::ReleaseBefore(Box::new(Effect::None), Box::new(release));
    assert!(!fixture.run.route.is_removed());

    effect.fence();

    assert!(fixture.run.route.is_removed());
    assert!(!fixture.run.stopped.is_cancelled());
}
