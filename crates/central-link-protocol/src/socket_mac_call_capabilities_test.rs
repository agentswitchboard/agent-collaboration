use super::*;
use workspace_ids::ApprovalRequestId;

fn ending_item(ordinal: usize) -> MacCallDeliveryKey {
    let request = format!("019f0000-0000-7000-8000-{ordinal:012x}")
        .parse::<ApprovalRequestId>()
        .unwrap();
    MacCallDeliveryKey::Ending(
        request,
        "019f0000-0000-7000-8000-ffffffffffff".parse().unwrap(),
    )
}

#[test]
fn empty_announcement_is_final_and_cannot_claim_an_item() {
    let mut socket = SocketMacCallState::default();
    socket
        .announce(MacCapabilities {
            handled_calls: HandledMacCalls::default(),
        })
        .unwrap();
    assert_eq!(
        socket.begin(ending_item(1)),
        Err(MacCallSkip::KindNotAdvertised)
    );
    let ending = HandledMacCalls::try_from(vec![MacCallKind::DeliverEnding]).unwrap();
    assert_eq!(
        socket.announce(MacCapabilities {
            handled_calls: ending
        }),
        Err(DuplicateMacCapabilities)
    );
}

#[test]
fn saturation_waits_for_settled_inflight_and_is_observed_once() {
    let mut socket = SocketMacCallState::default();
    let ending = HandledMacCalls::try_from(vec![MacCallKind::DeliverEnding]).unwrap();
    socket
        .announce(MacCapabilities {
            handled_calls: ending,
        })
        .unwrap();
    for ordinal in 0..MAX_SOCKET_MAC_CALL_ITEMS {
        assert_eq!(socket.begin(ending_item(ordinal)), Ok(()));
        assert_eq!(
            socket.begin(ending_item(ordinal)),
            Err(MacCallSkip::AlreadyOffered)
        );
    }
    let deferred = ending_item(MAX_SOCKET_MAC_CALL_ITEMS);
    assert_eq!(
        socket.begin(deferred.clone()),
        Err(MacCallSkip::FirstSaturation { capacity: 96 })
    );
    assert_eq!(socket.begin(deferred.clone()), Err(MacCallSkip::Saturated));
    assert!(!socket.reclaim_settled(&ending_item(0)));
    assert_eq!(socket.begin(deferred.clone()), Err(MacCallSkip::Saturated));
    assert!(socket.finish(&ending_item(0)));
    assert_eq!(socket.begin(deferred.clone()), Ok(()));
    assert!(!socket.finish(&deferred));
    assert_eq!(
        socket.begin(deferred.clone()),
        Err(MacCallSkip::AlreadyOffered)
    );
    assert_eq!(socket.begin_recovery(deferred.clone()), Ok(()));
    assert_eq!(
        socket.begin_recovery(deferred.clone()),
        Err(MacCallSkip::AlreadyOffered)
    );
    assert!(!socket.finish_done(&deferred));
    assert_eq!(
        socket.begin_recovery(deferred),
        Err(MacCallSkip::AlreadyOffered)
    );
    assert_eq!(
        socket.begin(ending_item(MAX_SOCKET_MAC_CALL_ITEMS + 1)),
        Ok(())
    );
    assert_eq!(
        socket.begin(ending_item(MAX_SOCKET_MAC_CALL_ITEMS + 2)),
        Err(MacCallSkip::Saturated)
    );
    assert!(serde_json::to_vec(&socket).unwrap().len() < 12 * 1024);
}

fn notice_item(ordinal: usize) -> MacCallDeliveryKey {
    MacCallDeliveryKey::Notice(
        format!("019f0000-0000-7000-8001-{ordinal:012x}")
            .parse()
            .unwrap(),
        "019f0000-0000-7000-8000-ffffffffffff".parse().unwrap(),
    )
}

#[test]
fn full_ledger_prefers_the_oldest_acknowledged_notice_to_a_missed_item() {
    let mut socket = SocketMacCallState::default();
    socket
        .announce(MacCapabilities {
            handled_calls: vec![MacCallKind::ApprovalNotice, MacCallKind::DeliverEnding]
                .try_into()
                .unwrap(),
        })
        .unwrap();
    socket.begin(ending_item(0)).unwrap();
    socket.begin(ending_item(1)).unwrap();
    assert!(!socket.finish(&ending_item(1)));
    for ordinal in 2..4 {
        socket.begin(notice_item(ordinal)).unwrap();
        assert!(!socket.finish_done(&notice_item(ordinal)));
    }
    for ordinal in 4..96 {
        socket.begin(ending_item(ordinal)).unwrap();
    }
    assert!(serde_json::to_vec(&socket).unwrap().len() < 12 * 1024);
    for (ordinal, evicted) in [
        (96, notice_item(2)),
        (97, notice_item(3)),
        (98, ending_item(1)),
    ] {
        socket.begin(ending_item(ordinal)).unwrap();
        assert!(!socket.items.iter().any(|(key, _)| key == &evicted));
        assert_eq!(
            socket.begin(ending_item(0)),
            Err(MacCallSkip::AlreadyOffered)
        );
    }
    assert_eq!(
        socket.begin(ending_item(99)),
        Err(MacCallSkip::FirstSaturation { capacity: 96 })
    );
    assert!(socket.finish(&ending_item(0)));
    socket.begin(ending_item(99)).unwrap();
}

#[test]
fn ninety_six_misses_leave_room_for_the_next_ending() {
    let mut socket = SocketMacCallState::default();
    socket
        .announce(MacCapabilities {
            handled_calls: vec![MacCallKind::DeliverEnding].try_into().unwrap(),
        })
        .unwrap();
    for index in 0..96 {
        socket.begin(ending_item(index)).unwrap();
        assert!(!socket.finish(&ending_item(index)));
    }
    socket.begin(ending_item(96)).unwrap();
    assert_eq!(socket.items[0].0, ending_item(1));
    assert_eq!(socket.items.len(), 96);
}

#[test]
fn version_0_1_254_finished_entries_are_recoverable_and_never_rewritten_as_finished() {
    // Frozen serde writer from v0.1.254, socket_mac_call_capabilities.rs:12-20,
    // 43-51. The key, announcement and saturation types are unchanged.
    #[derive(Serialize)]
    struct SavedSocket {
        #[serde(rename = "a")]
        announcement: Option<HandledMacCalls>,
        #[serde(rename = "i")]
        items: Vec<(MacCallDeliveryKey, SavedPhase)>,
        #[serde(rename = "s")]
        saturation: MacCallSaturation,
    }
    #[derive(Serialize)]
    enum SavedPhase {
        #[serde(rename = "i")]
        InFlight,
        #[serde(rename = "f")]
        Finished,
        #[serde(rename = "s")]
        SettledInFlight,
    }
    let saved = serde_json::to_string(&SavedSocket {
        announcement: Some(vec![MacCallKind::DeliverEnding].try_into().unwrap()),
        items: vec![
            (ending_item(1), SavedPhase::InFlight),
            (ending_item(2), SavedPhase::Finished),
            (ending_item(3), SavedPhase::SettledInFlight),
        ],
        saturation: MacCallSaturation::Unobserved,
    })
    .unwrap();
    assert!(saved.contains(r#""f""#));
    let mut socket: SocketMacCallState = serde_json::from_str(&saved).unwrap();
    assert_eq!(
        socket.items,
        [
            (ending_item(1), MacCallAttemptPhase::InFlight),
            (ending_item(2), MacCallAttemptPhase::Missed),
            (ending_item(3), MacCallAttemptPhase::SettledInFlight),
        ]
    );
    let encoded = serde_json::to_string(&socket).unwrap();
    assert!(!encoded.contains(r#""f""#));
    assert!(encoded.contains(r#""m""#));
    assert_eq!(socket.begin_recovery(ending_item(2)), Ok(()));
    assert_eq!(
        socket.begin_recovery(ending_item(1)),
        Err(MacCallSkip::AlreadyOffered)
    );
    assert_eq!(
        socket.pending_approvals(),
        [ending_item(1), ending_item(2), ending_item(3)]
    );
    socket.reconcile_abandoned(&ending_item(1), true);
    socket.reconcile_abandoned(&ending_item(3), false);
    assert_eq!(socket.items.len(), 2);
    assert_eq!(socket.pending_approvals(), [ending_item(2)]);
    assert_eq!(socket.begin_recovery(ending_item(1)), Ok(()));
    socket.reconcile_abandoned(&ending_item(1), false);
    assert_eq!(socket.items.len(), 1);
}

#[test]
fn finish_settled_removes_the_slot_and_resumes_a_saturated_ledger() {
    let mut socket = SocketMacCallState::default();
    socket
        .announce(MacCapabilities {
            handled_calls: HandledMacCalls::try_from(vec![MacCallKind::ApprovalNotice]).unwrap(),
        })
        .unwrap();
    for index in 0..MAX_SOCKET_MAC_CALL_ITEMS {
        assert_eq!(socket.begin(notice_item(index)), Ok(()));
    }
    assert_eq!(
        socket.begin(notice_item(MAX_SOCKET_MAC_CALL_ITEMS)),
        Err(MacCallSkip::FirstSaturation {
            capacity: MAX_SOCKET_MAC_CALL_ITEMS,
        })
    );
    assert!(socket.finish_settled(&notice_item(0)));
    assert!(!socket.remembers(&notice_item(0)));
    assert_eq!(socket.items.len(), MAX_SOCKET_MAC_CALL_ITEMS - 1);
    assert_eq!(socket.begin(notice_item(MAX_SOCKET_MAC_CALL_ITEMS)), Ok(()));
}

#[test]
fn defer_for_capacity_releases_claim_and_resumes_when_a_place_frees() {
    let mut socket = SocketMacCallState::default();
    socket
        .announce(MacCapabilities {
            handled_calls: HandledMacCalls::try_from(vec![MacCallKind::DeliverEnding]).unwrap(),
        })
        .unwrap();
    let first = ending_item(0);
    let deferred = ending_item(1);
    assert_eq!(socket.begin(first.clone()), Ok(()));
    assert_eq!(socket.begin(deferred.clone()), Ok(()));
    assert!(!socket.defer_for_capacity(&deferred, false));
    assert!(!socket.remembers(&deferred));
    assert!(socket.finish_done(&first));
    assert!(!socket.finish_done(&first));
    assert_eq!(socket.begin(deferred.clone()), Ok(()));
    assert!(socket.defer_for_capacity(&deferred, true));
    assert!(!socket.remembers(&deferred));
}

#[path = "generated_socket_ledger_test.rs"]
mod generated_socket_ledger_test;

#[test]
fn control_sync_single_acknowledgement_cannot_cover_an_earlier_miss() {
    let mut socket = SocketMacCallState::default();
    let (first, clean) = socket.mark_control_sync_pending();
    assert!(clean);
    socket.mark_single_control_sync_clean_if_epoch(first, clean);
    assert_eq!(socket.pending_control_sync_epoch(), None);

    let (missed, _) = socket.mark_control_sync_pending();
    let (other, was_clean) = socket.mark_control_sync_pending();
    assert!(!was_clean);
    assert_ne!(other, missed);
    socket.mark_single_control_sync_clean_if_epoch(other, was_clean);
    assert_eq!(socket.pending_control_sync_epoch(), Some(other));
    socket.mark_full_control_sync_clean_if_epoch(other);
    assert_eq!(socket.pending_control_sync_epoch(), None);
}

#[test]
fn control_sync_late_acknowledgements_preserve_a_newer_change() {
    let mut socket = SocketMacCallState::default();
    let (close, was_clean) = socket.mark_control_sync_pending();
    let walk = socket.pending_control_sync_epoch().unwrap();
    let (reopen, _) = socket.mark_control_sync_pending();
    socket.mark_single_control_sync_clean_if_epoch(close, was_clean);
    assert_eq!(socket.pending_control_sync_epoch(), Some(reopen));
    socket.mark_full_control_sync_clean_if_epoch(walk);
    assert_eq!(socket.pending_control_sync_epoch(), Some(reopen));
}

#[test]
fn control_sync_survives_full_ledger_and_attachment_reload() {
    let mut socket: SocketMacCallState =
        serde_json::from_str(r#"{"a":null,"i":[],"s":"n"}"#).unwrap();
    assert_eq!(socket.pending_control_sync_epoch(), None);
    socket
        .announce(MacCapabilities {
            handled_calls: vec![MacCallKind::DeliverEnding].try_into().unwrap(),
        })
        .unwrap();
    for index in 0..MAX_SOCKET_MAC_CALL_ITEMS {
        socket.begin(ending_item(index)).unwrap();
    }
    for _ in 0..97 {
        let _ = socket.mark_control_sync_pending();
    }
    let saved = serde_json::to_vec(&socket).unwrap();
    let mut restored: SocketMacCallState = serde_json::from_slice(&saved).unwrap();
    restored.reopen_missed();
    assert_eq!(restored.pending_control_sync_epoch(), Some(97));
    assert_eq!(restored.pending_approvals(), socket.pending_approvals());
    restored.mark_full_control_sync_clean_if_epoch(97);
    assert_eq!(restored.pending_control_sync_epoch(), None);
}
