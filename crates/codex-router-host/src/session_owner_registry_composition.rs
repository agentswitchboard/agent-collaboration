//! Adopt provider IDs and replace failed session-owner incarnations.

use crate::session_store_lane::{MarkedInput, SessionStoreLane, SessionStoreOfferError};
use collaboration_protocol::{OperationId, SessionRef};
#[cfg(test)]
use provider_session_machines::harness_lifecycle::SlotEvidence;
#[cfg(test)]
use provider_session_machines::session_owner::DispatchAuthorization;
use provider_session_machines::{
    SessionGeneration,
    session_owner::{
        ConnectionEpoch, OwnerAddress, OwnerEvidence, OwnerIncarnation, OwnerInputEvidence,
    },
};
use router_clock::RuntimeClock;
use session_event_model::InputId;
use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroUsize,
    sync::{Arc, Mutex},
};
use switchboard_approval_custody::SessionOwnerApprovalBindings;

#[cfg(test)]
use switchboard_session_store::ProviderOperationStore;

use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::*;
#[path = "session_owner_registry_approval_test.rs"]
mod approval_tests;
#[path = "session_owner_registry_test.rs"]
mod tests;
#[path = "session_owner_registry_v2_model_test.rs"]
mod v2_model_tests;

/// Project the complete ACP snapshot used by the raw-slot registry fixture.
#[cfg(test)]
fn answer_complete_acp_snapshot(
    inputs: &BTreeSet<InputId>,
    slots: &[(DispatchAuthorization, SlotEvidence)],
) -> OwnerEvidence {
    let mut by_input = BTreeMap::<InputId, Vec<_>>::new();
    for (authorization, evidence) in slots {
        by_input
            .entry(authorization.input_id.clone())
            .or_default()
            .push((authorization.clone(), *evidence));
    }
    inputs
        .iter()
        .map(|input| {
            let answer = match by_input.remove(input) {
                None => OwnerInputEvidence::NeverOffered,
                Some(slots) if slots.iter().any(|(_, slot)| *slot == SlotEvidence::Taken) => {
                    OwnerInputEvidence::Taken { slots }
                }
                Some(slots) if slots.iter().all(|(_, slot)| *slot == SlotEvidence::Revoked) => {
                    OwnerInputEvidence::Withdrawn { slots }
                }
                Some(slots) => OwnerInputEvidence::NoEvidence { slots },
            };
            (input.clone(), answer)
        })
        .collect()
}
