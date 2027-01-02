use super::*;

#[test]
fn due_changes_survive_interleaved_event_flushes_and_each_batch_flushes_once() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let receipts = seen.clone();
    let changes = LiveChanges::new(Arc::new(move |topics: LiveTopicSet| {
        receipts.lock().unwrap().push(topics.topics())
    }));
    for batch in 0..2 {
        let scope = changes.due_batch();
        for _ in 0..200 {
            changes.mark_due_approval_committed();
            drop(changes.event());
        }
        assert_eq!(seen.lock().unwrap().len(), batch);
        drop(scope);
    }
    let event = changes.event();
    changes.mark_committed(LiveTopic::Workspaces);
    changes.mark_committed(LiveTopic::Inbox);
    changes.mark_committed(LiveTopic::Machines);
    changes.mark_committed(LiveTopic::Boards);
    changes.mark_committed(LiveTopic::Approvals);
    changes.mark_committed(LiveTopic::Machines);
    changes.mark_committed(LiveTopic::Workspaces);
    drop(event);
    use LiveTopic::{Approvals, Boards, Inbox, Machines, Workspaces};
    assert_eq!(
        *seen.lock().unwrap(),
        [
            vec![Approvals],
            vec![Approvals],
            vec![Approvals, Machines, Boards, Inbox, Workspaces],
        ]
    );
}
