//! The internal merge of the log's approval waits with Central's list (R49, V26).
//!
//! Central owns whether an approval is waiting; the log only says what this Mac saw. The log
//! is never read as a list of pending approvals. DEL-14's read call serves this merge.

use std::collections::BTreeMap;

use crate::{StoredApprovalWait, schema::WaitLocalState};

/// What Central's list says about one approval.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CentralApprovalState {
    Waiting,
    Decided,
}

/// Central's list as the merge receives it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CentralApprovalList {
    /// Central could not be asked; the answer is "unavailable", never an empty list.
    Unavailable,
    Listed(BTreeMap<String, CentralApprovalState>),
}

/// One approval as the merged view shows it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ApprovalViewEntry {
    /// Central says it is waiting and this Mac still holds the wait.
    Waiting { private_ref: String },
    /// Central says it is waiting but this Mac's wait closed: no longer waiting here.
    NoLongerWaiting { private_ref: String },
}

/// The merged answer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ApprovalView {
    Unavailable,
    Listed(Vec<ApprovalViewEntry>),
}

/// Merges Central's list with the log's waits. Only Central's waiting entries can appear: a
/// decided approval is never pending, and a wait the log holds that Central does not list is
/// not made up as pending.
#[must_use]
pub fn merge_approval_view(
    central: &CentralApprovalList,
    log_waits: &[StoredApprovalWait],
) -> ApprovalView {
    let CentralApprovalList::Listed(central) = central else {
        return ApprovalView::Unavailable;
    };
    let local: BTreeMap<&str, WaitLocalState> = log_waits
        .iter()
        .map(|wait| (wait.private_ref.as_str(), wait.local_state))
        .collect();
    ApprovalView::Listed(
        central
            .iter()
            .filter_map(|(private_ref, state)| match state {
                CentralApprovalState::Decided => None,
                CentralApprovalState::Waiting => Some(match local.get(private_ref.as_str()) {
                    Some(WaitLocalState::Closed | WaitLocalState::Interrupted) => {
                        ApprovalViewEntry::NoLongerWaiting {
                            private_ref: private_ref.clone(),
                        }
                    }
                    Some(WaitLocalState::Open) | None => ApprovalViewEntry::Waiting {
                        private_ref: private_ref.clone(),
                    },
                }),
            })
            .collect(),
    )
}

#[cfg(test)]
#[path = "approval_view_test.rs"]
mod tests;
