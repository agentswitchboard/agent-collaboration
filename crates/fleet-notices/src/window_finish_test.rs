use super::{NoticeWindowFinish, WindowFinishEffect, WindowFinishEvent, WindowFinishState};
use central_engine_model::{Context, EngineTime, IdSource, Machine, check_transitions};
use workspace_ids::NotificationWindowId;

struct NoIds;
impl IdSource for NoIds {
    fn next_id(&mut self) -> uuid::Uuid {
        uuid::Uuid::nil()
    }
}

fn window() -> NotificationWindowId {
    "0190a6a0-0000-7000-8000-000000000001".parse().unwrap()
}

#[test]
fn discard_drops_an_open_window_and_only_declared_edges_exist() {
    let mut ids = NoIds;
    let mut context = Context {
        now: EngineTime::UNIX_EPOCH,
        ids: &mut ids,
    };
    check_transitions::<NoticeWindowFinish>(
        [
            (
                WindowFinishState::Open { window: window() },
                WindowFinishEvent::Discard,
            ),
            (WindowFinishState::Dropped, WindowFinishEvent::Discard),
        ],
        &mut context,
    )
    .unwrap();

    let (next, effects) = NoticeWindowFinish::transition(
        &WindowFinishState::Open { window: window() },
        WindowFinishEvent::Discard,
        &mut context,
    )
    .unwrap();

    assert_eq!(next, WindowFinishState::Dropped);
    assert_eq!(effects, vec![WindowFinishEffect::DropWindow(window())]);
    assert!(
        NoticeWindowFinish::transition(
            &WindowFinishState::Dropped,
            WindowFinishEvent::Discard,
            &mut context
        )
        .is_err()
    );
    assert_eq!(
        NoticeWindowFinish::next_due(&WindowFinishState::Dropped),
        None
    );
}
