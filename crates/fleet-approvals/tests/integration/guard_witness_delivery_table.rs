//! Cell witnesses for the holder reply table (guard map G26, G28).
//!
//! `DeliverEndingReply::delivery_after_reply` maps a holder's exact reply and the stored
//! delivery to the next delivery. Each test checks one cell of that table, so removing that
//! cell alone changes what the test observes.
use approval_request_protocol::{DeliverEndingReply, Delivery};

fn after(reply: DeliverEndingReply, current: Delivery) -> Delivery {
    reply.delivery_after_reply(current)
}

#[test]
fn a_received_reply_on_an_owed_ending_marks_it_received() {
    // Act
    let next = after(DeliverEndingReply::Received {}, Delivery::Owed {});

    // Assert
    assert_eq!(
        next,
        Delivery::ReceivedByHolder {},
        "a received reply left an owed ending unreceived"
    );
}

#[test]
fn a_received_reply_on_a_closed_delivery_marks_it_received() {
    // Act
    let next = after(
        DeliverEndingReply::Received {},
        Delivery::ClosedWithoutReceipt {},
    );

    // Assert
    assert_eq!(
        next,
        Delivery::ReceivedByHolder {},
        "a received reply left a closed delivery unreceived"
    );
}

#[test]
fn a_later_reply_never_takes_a_received_delivery_back() {
    for reply in [
        DeliverEndingReply::StopOwed {},
        DeliverEndingReply::NotHeld {},
        DeliverEndingReply::HolderNotReady {},
        DeliverEndingReply::EndingDiffers {},
    ] {
        // Act
        let next = after(reply, Delivery::ReceivedByHolder {});

        // Assert
        assert_eq!(
            next,
            Delivery::ReceivedByHolder {},
            "a later {reply:?} reply took a received delivery back"
        );
    }
}

#[test]
fn a_stop_owed_reply_keeps_an_owed_ending_owed() {
    // Act
    let next = after(DeliverEndingReply::StopOwed {}, Delivery::Owed {});

    // Assert
    assert_eq!(
        next,
        Delivery::Owed {},
        "a stop-owed reply settled an owed ending"
    );
}

#[test]
fn a_holder_not_ready_reply_keeps_an_owed_ending_owed() {
    // Act
    let next = after(DeliverEndingReply::HolderNotReady {}, Delivery::Owed {});

    // Assert
    assert_eq!(
        next,
        Delivery::Owed {},
        "a holder-not-ready reply settled an owed ending"
    );
}

#[test]
fn an_ending_differs_reply_keeps_an_owed_ending_owed() {
    // Act
    let next = after(DeliverEndingReply::EndingDiffers {}, Delivery::Owed {});

    // Assert
    assert_eq!(
        next,
        Delivery::Owed {},
        "an ending-differs reply settled an owed ending"
    );
}
