//! The live callback entry point uses the owner's real inline completion carrier.

use super::recording::{attach_after_load, load_with_session_log, within_steps};
use super::*;
use crate::session_owner_ingress::SessionOwnerIngress;
use provider_session_machines::{
    SessionGeneration,
    harness_lifecycle::{CallbackAdmission, HarnessCallbackIngress, HarnessSessionId},
};

#[tokio::test]
async fn inline_callback_ingress_admits_live_and_rejects_ended_generations_with_outstanding_replies()
 {
    within_steps(
        2_000_000,
        "callback setup, admission, publication and shutdown",
        exercise_callback_ingress(),
    )
    .await;
}

async fn exercise_callback_ingress() {
    let (setup, _log, _) = load_with_session_log(ScriptControls::default()).await;
    let ingress = SessionOwnerIngress::default();
    ingress.attach(&setup.door);
    let session = HarnessSessionId(SCRIPTED_SESSION.to_owned());
    let generation = ingress.current_generation(&session);
    assert_ne!(generation, SessionGeneration::UNTRACKED);
    let board = ProviderIdentity::session_to_board(&setup.target).expect("board session");
    let mut publications = setup
        .hub
        .owner_inbox(board.clone(), NonZeroUsize::MIN)
        .0
        .capacity_returned();
    let observe_texts = |snapshot: collaboration_contracts::SessionEventAttachment| {
        snapshot
            .snapshot
            .into_iter()
            .filter_map(|event| match event.event {
                SessionEvent::ItemStarted { item } => item.text,
                _ => None,
            })
            .collect::<Vec<_>>()
    };

    assert_eq!(
        ingress.report_for_generation(
            &session,
            generation,
            script::item_event("callback-admitted")
        ),
        CallbackAdmission::Admitted,
    );
    within_steps(250_000, "first admitted callback publication", async {
        loop {
            let heard = observe_texts(attach_after_load(&setup).await.attachment);
            if heard.iter().any(|text| text == "callback-admitted") {
                break;
            }
            publications
                .changed()
                .await
                .expect("admitted callback published");
        }
    })
    .await;
    // No await on this current-thread runtime. All these inline replies are
    // still in the owner's queue when the next callbacks arrive.
    for index in 0..96 {
        assert_eq!(
            ingress.report_for_generation(
                &session,
                generation,
                script::item_event(&format!("outstanding-{index}")),
            ),
            CallbackAdmission::Admitted
        );
    }
    assert_eq!(
        ingress.report_for_generation(
            &session,
            SessionGeneration::UNTRACKED,
            script::item_event("callback-ended")
        ),
        CallbackAdmission::Ended,
        "a stale generation has already ended even with pending replies",
    );
    assert_eq!(
        ingress.report_for_generation(
            &session,
            generation,
            script::item_event("callback-under-load")
        ),
        CallbackAdmission::Admitted,
        "an exact live generation still admits the callback",
    );
    assert_eq!(
        ingress.report_for_generation(
            &session,
            generation,
            script::item_event("callback-after-capacity")
        ),
        CallbackAdmission::Admitted,
    );
    let heard = within_steps(
        250_000,
        "final callback publication after 96 pending replies",
        async {
            loop {
                let heard = observe_texts(
                    setup
                        .hub
                        .attach_loaded_live(&board)
                        .await
                        .expect("retained callbacks"),
                );
                if heard.iter().any(|text| text == "callback-after-capacity") {
                    break heard;
                }
                publications
                    .changed()
                    .await
                    .expect("publications advanced past the matrix");
            }
        },
    )
    .await;
    assert_eq!(
        heard
            .iter()
            .filter(|text| text.starts_with("callback-"))
            .map(String::as_str)
            .collect::<Vec<_>>(),
        [
            "callback-admitted",
            "callback-under-load",
            "callback-after-capacity"
        ],
    );
    assert_eq!(ingress.current_generation(&session), generation);
    setup.door.shutdown().await;
}
