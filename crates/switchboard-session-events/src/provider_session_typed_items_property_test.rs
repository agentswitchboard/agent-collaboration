//! R24 against a model, across a whole Hegel campaign: drawn drafts and completions in
//! any order keep every item at its first id and place with its latest body. The
//! transitions the property claims to cover are counted from drawn operations only, after
//! each one's assertions pass, and checked once the campaign ends; a fixed suffix that
//! places, updates and completes one item stays as a regression and is not counted.

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use super::*;

/// One drawn change: which item, which family, and whether it is a draft or a completion.
struct DrawnStep {
    correlation: ItemCorrelation,
    complete: bool,
    drawn: bool,
}

fn drawn_step(case: &hegel::TestCase) -> DrawnStep {
    use hegel::generators as gs;
    let key = case.draw(gs::integers::<u8>().max_value(5));
    let family = match case.draw(gs::integers::<u8>().max_value(2)) {
        0 => ItemFamily::ToolCall,
        1 => ItemFamily::AgentMessage,
        _ => ItemFamily::UserMessage,
    };
    DrawnStep {
        correlation: named(family, &key.to_string()),
        complete: case.draw(gs::booleans()),
        drawn: true,
    }
}

/// A body for `family` whose text names the step, so a later draft is told apart.
fn step_body(family: ItemFamily, step: usize) -> (DraftItemBody, String) {
    let text = format!("body {step}");
    let body = match family {
        ItemFamily::ToolCall => DraftItemBody::Assistant(AssistantBody::ToolCall {
            call: Box::new(ToolCall {
                source_name: None,
                kind: ToolKind::Execute,
                title: Some(BoundedText::whole(text.clone())),
                action: ToolAction::NotReported,
                state: ToolState::Pending,
                locations: Vec::new(),
                omitted_locations: None,
            }),
        }),
        ItemFamily::UserMessage => {
            DraftItemBody::User(switchboard_session_payloads::UserBody::Message {
                text: BoundedText::whole(text.clone()),
                sender: String::new(),
                display_alias: None,
                body_ref: None,
            })
        }
        _ => message_body(&text),
    };
    (body, text)
}

fn body_text(item: &Item) -> Option<&str> {
    match &item.body {
        ItemBody::Assistant {
            body: AssistantBody::ToolCall { call },
            ..
        } => call.title.as_ref().map(BoundedText::text),
        ItemBody::Assistant {
            body: AssistantBody::Message { text },
            ..
        }
        | ItemBody::User {
            body: switchboard_session_payloads::UserBody::Message { text, .. },
        } => Some(text.text()),
        _ => None,
    }
}

/// A transition a drawn operation made, as the model classifies it before applying it.
#[derive(Clone, Copy, Debug)]
enum Transition {
    Placed,
    /// The first draft of an agent string already placed under another family.
    PlacedBesideAnotherFamily,
    RepeatedUpdate,
    /// A draft of an item already completed.
    UpdateAfterCompletion,
    Completed,
    /// A completion of an item already completed or never drafted.
    IgnoredCompletion,
}

/// How often drawn operations reached each transition across the campaign, counted only
/// after the step's assertions passed.
#[derive(Default)]
struct GeneratedReach([AtomicUsize; 6]);

impl GeneratedReach {
    fn record(&self, transition: Transition) {
        if let Some(count) = self.0.get(transition as usize) {
            count.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn assert_every_transition_reached(&self) {
        let transitions = [
            Transition::Placed,
            Transition::PlacedBesideAnotherFamily,
            Transition::RepeatedUpdate,
            Transition::UpdateAfterCompletion,
            Transition::Completed,
            Transition::IgnoredCompletion,
        ];
        let reach = transitions.map(|transition| {
            (
                transition,
                self.0[transition as usize].load(Ordering::Relaxed),
            )
        });
        assert!(
            reach.iter().all(|(_, count)| *count > 0),
            "drawn operations reached every transition: {reach:?}"
        );
    }
}

/// One case of the property: drawn steps, then the fixed suffix.
fn check_any_draft_order(case: &hegel::TestCase, reach: &GeneratedReach) {
    use hegel::generators as gs;
    let mut view = TypedItemView::new(4096);
    let mut changes = view.attach(0).receiver;
    // The model: first-draft order, each item's first id and place, latest text, completion.
    let mut drafted: Vec<ItemCorrelation> = Vec::new();
    let mut placed: std::collections::HashMap<
        ItemCorrelation,
        (switchboard_session_payloads::ItemId, ItemOrder),
    > = std::collections::HashMap::new();
    let mut latest: std::collections::HashMap<ItemCorrelation, String> =
        std::collections::HashMap::new();
    let mut completed = std::collections::HashSet::new();
    let mut steps = (0..case.draw(gs::integers::<u8>().max_value(40)))
        .map(|_| drawn_step(case))
        .collect::<Vec<_>>();
    let last = named(ItemFamily::ToolCall, "every-case");
    steps.extend([false, false, true].map(|complete| DrawnStep {
        correlation: last.clone(),
        complete,
        drawn: false,
    }));
    for (
        step,
        DrawnStep {
            correlation,
            complete,
            drawn,
        },
    ) in steps.into_iter().enumerate()
    {
        // Arrange: the transition the model expects.
        let transition = if complete {
            if placed.contains_key(&correlation) && !completed.contains(&correlation) {
                Transition::Completed
            } else {
                Transition::IgnoredCompletion
            }
        } else if completed.contains(&correlation) {
            Transition::UpdateAfterCompletion
        } else if placed.contains_key(&correlation) {
            Transition::RepeatedUpdate
        } else if placed
            .keys()
            .any(|other| other.source_key == correlation.source_key)
        {
            Transition::PlacedBesideAnotherFamily
        } else {
            Transition::Placed
        };

        // Act
        let fact = if complete {
            TypedItemFact::Completed {
                correlation: correlation.clone(),
            }
        } else {
            let (body, text) = step_body(correlation.family, step);
            latest.insert(correlation.clone(), text);
            TypedItemFact::Drafted {
                correlation: correlation.clone(),
                body,
            }
        };
        view.apply(fact, 0).expect("applied");

        // Assert: the change the model expects, and only it.
        let change = changes.try_recv().ok();
        match transition {
            Transition::Completed => {
                completed.insert(correlation.clone());
                assert_eq!(
                    change,
                    Some(TypedItemChange::Completed(placed[&correlation].0.clone()))
                );
            }
            Transition::IgnoredCompletion => assert_eq!(
                change, None,
                "no change for a repeated or unknown completion"
            ),
            Transition::RepeatedUpdate | Transition::UpdateAfterCompletion => {
                let (id, order) = &placed[&correlation];
                assert!(matches!(&change,
                    Some(TypedItemChange::Updated(item)) if item.id == *id && item.order == *order));
            }
            Transition::Placed | Transition::PlacedBesideAnotherFamily => {
                let Some(TypedItemChange::Placed(item)) = change else {
                    panic!("a first draft is placed, got {change:?}");
                };
                assert!(
                    placed.values().all(|(id, _)| *id != item.id),
                    "a new item, family or string, gets a new id"
                );
                drafted.push(correlation.clone());
                placed.insert(correlation.clone(), (item.id, item.order));
            }
        }

        // Assert: the whole view against the model.
        let snapshot = view.snapshot(0).items;
        assert_eq!(
            snapshot.len(),
            drafted.len(),
            "every drafted item is present"
        );
        for (item, correlation) in snapshot.iter().zip(&drafted) {
            let (id, order) = &placed[correlation];
            assert_eq!(
                (&item.id, item.order),
                (id, *order),
                "first id and place kept"
            );
            assert_eq!(view.correlation_of(&item.id).as_ref(), Some(correlation));
            assert_eq!(
                body_text(item),
                Some(latest[correlation].as_str()),
                "latest body"
            );
            if let ItemBody::Assistant { group, .. } = &item.body {
                assert!(group.order < item.order);
            }
        }
        assert!(
            snapshot
                .windows(2)
                .all(|pair| pair[0].order < pair[1].order)
        );

        // Only a drawn operation whose assertions all passed counts toward reach.
        if drawn {
            reach.record(transition);
        }
    }
}

#[hegel::standalone_function]
fn draft_order_campaign(case: hegel::TestCase, reach: Arc<GeneratedReach>) {
    check_any_draft_order(&case, &reach);
}

/// The campaign holds the property in every case, and its drawn operations, not the fixed
/// suffix, reach every transition the property claims to cover.
#[test]
fn any_draft_order_keeps_every_item_at_its_first_place() {
    // Arrange
    let reach = Arc::new(GeneratedReach::default());

    // Act
    draft_order_campaign(Arc::clone(&reach));

    // Assert
    reach.assert_every_transition_reached();
}
