//! Where the typed view places items once the session has a log: never below the log's first
//! place, where a reader's baseline would miss them, and never below a place an earlier run
//! already saved.

use session_event_model::{ItemFamily, TypedItemFact};
use switchboard_session_log::{
    FIRST_ITEM_PLACE, PlaceWindow, SessionLogEventPayload, SessionLogSessionInput,
};
use switchboard_session_payloads::{
    BoundedText, FirstSeenAtMs, Item, ItemBody, ItemOrder, SessionBody, UserBody,
};

use super::super::{baseline, fixture, log_key, publisher, stamp, started};
use super::{completed, drafted, named, reply, saved_item_events};
use crate::{DurablePublicationOutcome, owner_inbox::HubPublicationFact};

/// A fresh session's first item, saved before the session had a log, takes the log's first
/// place, so a reader's baseline (every place after 0) holds it.
#[tokio::test]
async fn a_sessions_first_item_takes_the_logs_first_place_and_a_baseline_shows_it() {
    let fixture = fixture(8).await;
    let publisher = publisher(&fixture);
    let note = named(ItemFamily::SessionNote, "commands");
    publisher
        .publish_rebase(stamp(&fixture, 1), baseline())
        .await;

    let outcome = publisher
        .publish_commit(
            stamp(&fixture, 2),
            vec![
                drafted(
                    &note,
                    session_event_model::DraftItemBody::Session(SessionBody::Notice {
                        text: "review".to_owned(),
                    }),
                ),
                HubPublicationFact::Item(TypedItemFact::Completed { correlation: note }),
            ],
            0,
        )
        .await;
    let head = fixture
        .writer
        .head(&log_key())
        .await
        .expect("head")
        .expect("the save gave the session its log");
    let baseline_items = fixture
        .writer
        .items_as_of(
            &head.history_id,
            head.newest_event_number,
            PlaceWindow::Newer {
                after: 0,
                limit: 10,
            },
        )
        .await
        .expect("baseline read");

    assert_eq!(outcome, DurablePublicationOutcome::Applied);
    let [first] = baseline_items.as_slice() else {
        panic!("the baseline holds the session's first item: {baseline_items:?}");
    };
    assert_eq!(first.place, FIRST_ITEM_PLACE);
}

#[tokio::test]
async fn items_after_a_restart_take_places_after_every_place_the_log_already_holds() {
    let fixture = fixture(8).await;
    let earlier = Item {
        id: "earlier".parse().expect("item id"),
        turn: None,
        order: ItemOrder::from(7),
        first_seen_at_ms: FirstSeenAtMs::try_from(0_u64).expect("time"),
        body: ItemBody::User {
            body: UserBody::Message {
                text: BoundedText::whole("from the last run"),
                sender: String::new(),
                display_alias: None,
                body_ref: None,
            },
        },
    };
    fixture
        .writer
        .commit_events(
            log_key(),
            Some(SessionLogSessionInput {
                session_key: log_key(),
                agent_kind: None,
                agent_session_id: None,
            }),
            vec![
                fixture
                    .writer
                    .new_event(SessionLogEventPayload::ItemFinished { item: earlier }),
            ],
        )
        .await
        .expect("an item saved by an earlier run");
    // This run's hub has never seen the session: its view starts empty.
    let publisher = publisher(&fixture);
    let note = named(ItemFamily::AgentMessage, "after-restart");
    publisher
        .publish_rebase(stamp(&fixture, 1), baseline())
        .await;

    let outcome = publisher
        .publish_commit(
            stamp(&fixture, 2),
            vec![
                started("turn-1"),
                drafted(&note, reply("new")),
                completed(&note),
            ],
            0,
        )
        .await;
    let shown = fixture
        .hub
        .typed_items_snapshot(fixture.session.clone())
        .await
        .expect("typed items");
    let saved = saved_item_events(&fixture).await;

    assert_eq!(outcome, DurablePublicationOutcome::Applied);
    let [new_item] = shown.items.as_slice() else {
        panic!("one item is shown: {:?}", shown.items);
    };
    assert!(
        new_item.order.get() > 7,
        "the new item sorts after the saved one: {}",
        new_item.order.get()
    );
    assert_eq!(
        saved.last(),
        Some(&(
            "finished",
            new_item.id.as_str().to_owned(),
            new_item.order.get()
        ))
    );
}

#[tokio::test]
async fn wait_for_settings_observes_a_setting_batch_queued_behind_an_item_save() {
    use session_event_model::{SessionEvent, SessionSettings};
    use std::time::Duration;

    let fixture = fixture(8).await;
    let publisher = publisher(&fixture);
    let old_settings = SessionSettings {
        model: Some("old".to_owned()),
        ..SessionSettings::default()
    };
    let new_settings = SessionSettings {
        model: Some("new".to_owned()),
        ..SessionSettings::default()
    };
    let mut initial = baseline();
    initial.settings = Some(old_settings);
    publisher.publish_rebase(stamp(&fixture, 1), initial).await;

    let note = named(ItemFamily::SessionNote, "commands");
    let save_note = publisher.publish_commit(
        stamp(&fixture, 2),
        vec![
            drafted(
                &note,
                session_event_model::DraftItemBody::Session(SessionBody::Notice {
                    text: "review".to_owned(),
                }),
            ),
            HubPublicationFact::Item(TypedItemFact::Completed { correlation: note }),
        ],
        0,
    );
    let publish_settings = publisher.publish_commit(
        stamp(&fixture, 3),
        vec![HubPublicationFact::Event(SessionEvent::SettingsChanged {
            settings: new_settings.clone(),
        })],
        0,
    );
    let waited =
        fixture
            .hub
            .wait_for_settings(&fixture.session, &new_settings, Duration::from_secs(10));
    let (note_outcome, settings_outcome, applied) =
        tokio::join!(save_note, publish_settings, waited);

    assert_eq!(note_outcome, DurablePublicationOutcome::Applied);
    assert_eq!(settings_outcome, DurablePublicationOutcome::Applied);
    assert!(
        applied,
        "wait_for_settings observes the queued setting change"
    );
    assert!(
        fixture
            .hub
            .wait_for_settings(&fixture.session, &new_settings, Duration::from_secs(10))
            .await,
        "already-applied settings return immediately"
    );
}
