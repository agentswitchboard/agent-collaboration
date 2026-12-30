use super::{
    HubPublication, HubPublicationFact, HubPublicationRefusal, HubPublicationStamp, InboxState,
    SessionHistory, SessionLogDurableCut, StoredSessionLogEvent,
};
pub(super) fn apply_publication(
    history: &mut SessionHistory,
    state: &mut InboxState,
    publication: HubPublication,
    observed_at_ms: u64,
) -> Result<HubPublicationStamp, HubPublicationRefusal> {
    let prior = state.last_applied;
    let next = prior.and_then(|sequence| sequence.checked_add(1));
    let stamp = match publication {
        HubPublication::Commit {
            stamp,
            facts,
            observed_at_seconds,
        } if next == Some(stamp.sequence) => {
            let (owner_facts, durable): (Vec<_>, Vec<_>) = facts
                .into_iter()
                .partition(|fact| !matches!(fact, HubPublicationFact::Durable(_)));
            history.apply_owner_facts(owner_facts, observed_at_seconds, observed_at_ms)?;
            install_durable_events(
                history,
                state,
                durable.into_iter().filter_map(|fact| match fact {
                    HubPublicationFact::Durable(event) => Some(*event),
                    _ => None,
                }),
            );
            stamp
        }
        HubPublication::Rebase { stamp, baseline } if stamp.sequence > prior.unwrap_or(0) => {
            history.rebase_owner_projection(*baseline, state.displaced_projection)?;
            state.displaced_projection = false;
            stamp
        }
        HubPublication::DurableCutRebase {
            stamp,
            baseline,
            durable_cut,
        } if stamp.sequence > prior.unwrap_or(0) => {
            check_durable_cut(state, &durable_cut)?;
            history.rebase_owner_projection(*baseline, state.displaced_projection)?;
            state.displaced_projection = false;
            install_durable_events(history, state, durable_cut.events);
            stamp
        }
        HubPublication::DurableCutRepair {
            incarnation,
            durable_cut,
        } => {
            check_durable_cut(state, &durable_cut)?;
            install_durable_events(history, state, durable_cut.events);
            // Stamp-neutral: the receipt names the owner stamp the inbox still stands at.
            return Ok(HubPublicationStamp {
                incarnation,
                sequence: prior.unwrap_or(0),
            });
        }
        _ => return Err(HubPublicationRefusal::OutOfSequence),
    };
    state.last_applied = Some(stamp.sequence);
    Ok(stamp)
}

/// A committed durable cut must reach back to what the inbox covers in the same log history,
/// or start that history from its first event. Installing it skips events already covered, so
/// nothing is shown twice, and coverage only moves forward.
fn check_durable_cut(
    state: &InboxState,
    cut: &SessionLogDurableCut,
) -> Result<(), HubPublicationRefusal> {
    let covered = if state.durable_history.as_ref() == Some(&cut.history_id) {
        state.durable_coverage.unwrap_or(0)
    } else {
        0
    };
    if cut.events_after > covered {
        // The cut would leave a hole between the coverage and its first event.
        return Err(HubPublicationRefusal::Projection);
    }
    Ok(())
}

fn install_durable_events(
    history: &mut SessionHistory,
    state: &mut InboxState,
    events: impl IntoIterator<Item = StoredSessionLogEvent>,
) {
    for event in events {
        if state.durable_history.as_ref() != Some(&event.history_id) {
            if event.event_number != 1 {
                // A later event of an unseen history cannot be installed without its start.
                break;
            }
            state.durable_history = Some(event.history_id.clone());
            state.durable_coverage = None;
            history.durable_events.clear();
        }
        let covered = state.durable_coverage.unwrap_or(0);
        if event.event_number <= covered {
            continue;
        }
        if event.event_number != covered.saturating_add(1) {
            break;
        }
        state.durable_coverage = Some(event.event_number);
        history.durable_events.insert(event.event_number, event);
    }
}
