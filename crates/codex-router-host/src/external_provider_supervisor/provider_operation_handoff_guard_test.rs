use super::*;
use hegel::generators as gs;
use reach_test_support::ReachTracker;

#[test]
fn s7_dispatch_receipt_loss_keeps_the_guard_until_the_blocker_is_visible() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut reach = ReachTracker::new(&[
        "precommit",
        "receipt lost",
        "competing writer",
        "known unsent",
    ]);
    let mut cases = 0;
    hegel::Hegel::new(|case| {
        let lost = case.draw(gs::booleans());
        let contenders = case.draw(gs::integers::<usize>().min_value(1).max_value(6));
        let elapsed = case.draw(gs::integers::<u64>().max_value(9999));
        runtime.block_on(check_handoff(lost, contenders, elapsed));
        if lost {
            reach.mark("receipt lost");
            reach.mark("competing writer");
        } else {
            reach.mark("precommit");
        }
        reach.mark("known unsent");
        cases += 1;
    })
    .settings(hegel::Settings::new().test_cases(300))
    .run();
    eprintln!("cases={cases} {reach:?}");
    assert!(cases >= 300);
    reach.assert_all_reached();
}

async fn check_handoff(lost: bool, contenders: usize, elapsed: u64) {
    use collaboration_protocol::{ProviderOperationKind, ProviderOperationStage};
    let rig = RestoreRig::new();
    let concrete = Arc::new(Mutex::new(rig.store().await));
    let host =
        ExternalProviderSupervisor::new(vec![], concrete.clone(), rig.clock.clone()).unwrap();
    rig.clock
        .advance(std::time::Duration::from_millis(elapsed))
        .unwrap();
    let id = OperationId::generate();
    let PreparedOperation::Admitted { live, .. } = host
        .prepare_operation_for_test(
            host.admission_deadline_for_test(),
            id.clone(),
            ProviderOperationKind::ConversationPrompt,
            binding(),
            Some(&rig.target),
        )
        .await
        .unwrap()
    else {
        panic!("fresh prompt must be admitted")
    };
    let slot = host
        .controller
        .test_state()
        .uncertainty
        .slot(&rig.target.endpoint);
    let pause = if lost {
        concrete
            .lock()
            .await
            .fail_next_dispatch_mark_receipt_of(&id);
        Some(slot.fixture.pause_residue_read(id.clone()))
    } else {
        concrete.lock().await.fail_next_dispatch_mark_of(&id);
        None
    };
    let mut handoff = Box::pin(host.run_operation_for_handoff(id.clone(), live, async {
        panic!("a failed mark cannot dispatch")
    }));
    if let Some((reached, release)) = pause {
        tokio::select! {
            reached=reached=>reached.expect("residue pause"),
            ()=&mut handoff=>panic!("receipt loss skipped residue preservation"),
        }
        let mut writers: Vec<_> = (0..contenders)
            .map(|_| host.services.store.lock())
            .collect();
        for writer in &mut writers {
            assert!(futures_util::poll!(writer).is_pending());
        }
        release.send(()).unwrap();
        let first = writers.remove(0);
        let mut first = std::pin::pin!(first);
        let (mut guard, finished) = tokio::select! {
            biased;
            guard=&mut first=>(guard,false),
            ()=&mut handoff=>(first.await,true),
        };
        let row = guard.inspect(&id).await.unwrap().unwrap();
        assert_eq!(row.stage, ProviderOperationStage::MayHaveDispatched);
        let blockers = crate::binding_dispatch_permit::lock(slot.outcomes.get().unwrap())
            .blockers(Some(&rig.target), false);
        assert!(blockers.contains(&id));
        drop(guard);
        for writer in writers {
            drop(writer.await);
        }
        if !finished {
            handoff.await;
        }
    } else {
        handoff.await;
    }
    let failure = host
        .wait(wait_request(id.clone()))
        .await
        .expect_err("mark was not acknowledged");
    assert_eq!(failure.effect, ProviderOperationEffect::None);
    let row = host
        .services
        .store
        .lock()
        .await
        .inspect(&id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        row.stage,
        if lost {
            ProviderOperationStage::MayHaveDispatched
        } else {
            ProviderOperationStage::Admitted
        }
    );
    assert_eq!(
        row.effect,
        if lost {
            ProviderOperationEffect::Unknown
        } else {
            ProviderOperationEffect::None
        }
    );
    host.shutdown().await.unwrap();
}
