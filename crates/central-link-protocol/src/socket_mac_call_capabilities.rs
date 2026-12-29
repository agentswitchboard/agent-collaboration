//! One admission and attempt ledger for the calls owned by a physical socket.

use crate::{HandledMacCalls, MacCall, MacCallKind, MacCapabilities};
use serde::{Deserialize, Serialize};
use workspace_ids::{ApprovalRequestId, CentralSessionId, RouterRunId};
use workspace_model::s4b_schedule_wire::{ScheduleRunId, StartAttempt};

/// Two UUIDv7 strings and compact tags per entry fit alongside the existing
/// authority and run comfortably within Workerd's 16 KiB attachment.
pub const MAX_SOCKET_MAC_CALL_ITEMS: usize = 96;

#[derive(Debug, Default, Deserialize, Serialize)]
pub struct SocketMacCallState {
    #[serde(rename = "a")]
    announcement: Option<HandledMacCalls>,
    #[serde(rename = "i")]
    items: Vec<(MacCallDeliveryKey, MacCallAttemptPhase)>,
    #[serde(rename = "s")]
    saturation: MacCallSaturation,
    // One full reconciliation covers any number of missed session changes.
    #[serde(rename = "ce", default)]
    control_sync_epoch: u64,
    #[serde(rename = "cd", default)]
    control_sync_dirty: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
#[serde(tag = "k", content = "v")]
pub enum MacCallDeliveryKey {
    #[serde(rename = "h")]
    Ending(ApprovalRequestId, RouterRunId),
    #[serde(rename = "n")]
    Notice(ApprovalRequestId, CentralSessionId),
    #[serde(rename = "r")]
    ScheduleRunStart(ScheduleRunId, StartAttempt),
}

impl MacCallDeliveryKey {
    pub const fn kind(&self) -> MacCallKind {
        match self {
            Self::Ending(..) => MacCallKind::DeliverEnding,
            Self::Notice(..) => MacCallKind::ApprovalNotice,
            Self::ScheduleRunStart(..) => MacCallKind::StartScheduleRun,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize, Serialize)]
enum MacCallAttemptPhase {
    #[serde(rename = "i")]
    InFlight,
    // A legacy finished attempt could have failed before the socket write.
    #[serde(rename = "m", alias = "f")]
    Missed,
    #[serde(rename = "d")]
    Done,
    #[serde(rename = "s")]
    SettledInFlight,
}

#[derive(Debug, Default, Deserialize, Serialize)]
enum MacCallSaturation {
    #[default]
    #[serde(rename = "n")]
    Unobserved,
    #[serde(rename = "r")]
    ReportedIdle,
    #[serde(rename = "d")]
    Deferred,
}

impl MacCallSaturation {
    fn defer(&mut self, capacity: usize) -> MacCallSkip {
        match std::mem::replace(self, Self::Deferred) {
            Self::Unobserved => MacCallSkip::FirstSaturation { capacity },
            Self::ReportedIdle | Self::Deferred => MacCallSkip::Saturated,
        }
    }

    fn resume(&mut self) -> bool {
        if matches!(self, Self::Deferred) {
            *self = Self::ReportedIdle;
            true
        } else {
            false
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("the socket already announced Mac call capabilities")]
pub struct DuplicateMacCapabilities;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MacCallSkip {
    KindNotAdvertised,
    AlreadyOffered,
    FirstSaturation { capacity: usize },
    Saturated,
}

impl SocketMacCallState {
    /// Take one snapshot per logical change and keep it through all retries.
    #[must_use]
    pub fn mark_control_sync_pending(&mut self) -> (u64, bool) {
        let was_clean = !self.control_sync_dirty;
        self.control_sync_epoch = self.control_sync_epoch.wrapping_add(1);
        self.control_sync_dirty = true;
        (self.control_sync_epoch, was_clean)
    }

    #[must_use]
    pub fn pending_control_sync_epoch(&self) -> Option<u64> {
        self.control_sync_dirty.then_some(self.control_sync_epoch)
    }

    pub fn mark_single_control_sync_clean_if_epoch(&mut self, epoch: u64, was_clean: bool) {
        // A single acknowledgement says nothing about an earlier miss on another session.
        if was_clean && self.control_sync_epoch == epoch {
            self.control_sync_dirty = false;
        }
    }

    pub fn mark_full_control_sync_clean_if_epoch(&mut self, epoch: u64) {
        if self.control_sync_epoch == epoch {
            self.control_sync_dirty = false;
        }
    }

    /// Empty and absent both handle no calls. Only absence allows an announcement.
    pub fn announce(
        &mut self,
        announcement: MacCapabilities,
    ) -> Result<(), DuplicateMacCapabilities> {
        if self.announcement.is_some() {
            return Err(DuplicateMacCapabilities);
        }
        self.announcement = Some(announcement.handled_calls);
        Ok(())
    }

    #[must_use]
    pub fn handles(&self, kind: MacCallKind) -> bool {
        self.announcement
            .as_ref()
            .is_some_and(|handled| handled.contains(kind))
    }

    /// The ordinary absence of an advertised call kind cannot start transport.
    pub fn check_kind(&self, kind: MacCallKind) -> Result<(), MacCallSkip> {
        if self.handles(kind) {
            Ok(())
        } else {
            Err(MacCallSkip::KindNotAdvertised)
        }
    }

    /// The generic, fixture or probe route cannot bypass capability admission.
    pub fn check_request(&self, request: &MacCall) -> Result<(), MacCallSkip> {
        match request {
            MacCall::ApplyMachineProfilePolicy(_) => {
                self.check_kind(MacCallKind::ApplyMachineProfilePolicy)
            }
            MacCall::BeginMachineOnboarding(_) => {
                self.check_kind(MacCallKind::BeginMachineOnboarding)
            }
            MacCall::SubmitMachineOnboardingEnvelope(_) => {
                self.check_kind(MacCallKind::SubmitMachineOnboardingEnvelope)
            }
            MacCall::CancelMachineOnboarding(_) => {
                self.check_kind(MacCallKind::CancelMachineOnboarding)
            }
            MacCall::SyncWorkspaceExtensions(_) => {
                self.check_kind(MacCallKind::SyncWorkspaceExtensions)
            }
            MacCall::DeliverEnding(_) => self.check_kind(MacCallKind::DeliverEnding),
            MacCall::ApprovalNotice(_) => self.check_kind(MacCallKind::ApprovalNotice),
            MacCall::StartScheduleRun(_) => self.check_kind(MacCallKind::StartScheduleRun),
            MacCall::CreateSession(_) => self.check_kind(MacCallKind::CreateSession),
            MacCall::ControlSession(_) => self.check_kind(MacCallKind::ControlSession),
            MacCall::PromptSession(_) => self.check_kind(MacCallKind::PromptSession),
            MacCall::StagePromptPart(_) => self.check_kind(MacCallKind::StagePromptPart),
            MacCall::ReadPromptPart(_) => self.check_kind(MacCallKind::ReadPromptPart),
            MacCall::DeliverRemotePromptOutcome(_) => {
                self.check_kind(MacCallKind::DeliverRemotePromptOutcome)
            }
            MacCall::SessionAdmissionApproved(_) => {
                self.check_kind(MacCallKind::SessionAdmissionApproved)
            }
            #[cfg(feature = "test-support")]
            MacCall::MacProbe(_) => Ok(()),
            #[cfg(all(test, not(feature = "test-support")))]
            MacCall::MacProbe(_) => Err(MacCallSkip::KindNotAdvertised),
        }
    }

    /// The Worker compares persisted claims with its live owners after waking.
    pub fn pending_approvals(&self) -> Vec<MacCallDeliveryKey> {
        self.items
            .iter()
            .filter_map(|(key, phase)| match (key, phase) {
                (
                    MacCallDeliveryKey::Ending(..) | MacCallDeliveryKey::Notice(..),
                    MacCallAttemptPhase::InFlight | MacCallAttemptPhase::SettledInFlight,
                ) => Some(key.clone()),
                _ => None,
            })
            .collect()
    }

    pub fn reconcile_abandoned(&mut self, key: &MacCallDeliveryKey, owed: bool) {
        if !owed {
            self.reclaim_settled(key);
        }
        self.finish(key);
    }

    pub fn excluded_from_renewal(&self) -> impl Iterator<Item = &MacCallDeliveryKey> {
        self.items
            .iter()
            .filter_map(|(key, phase)| (*phase != MacCallAttemptPhase::Missed).then_some(key))
    }

    /// A registration or renewal reopens missed claims; capacity alone never does.
    pub fn reopen_missed(&mut self) {
        self.items
            .retain(|(_, phase)| *phase != MacCallAttemptPhase::Missed);
    }

    pub fn remembers(&self, key: &MacCallDeliveryKey) -> bool {
        self.items.iter().any(|(existing, _)| existing == key)
    }

    pub fn has_missed_ending(&self) -> bool {
        self.items.iter().any(|(key, phase)| {
            matches!(key, MacCallDeliveryKey::Ending(..)) && *phase == MacCallAttemptPhase::Missed
        })
    }

    pub fn reopen_missed_endings(&mut self) {
        self.items.retain(|(key, phase)| {
            !matches!(key, MacCallDeliveryKey::Ending(..)) || *phase != MacCallAttemptPhase::Missed
        });
    }

    fn replacement(&self) -> Option<usize> {
        self.items
            .iter()
            .position(|(item, phase)| {
                matches!(item, MacCallDeliveryKey::Notice(..))
                    && *phase == MacCallAttemptPhase::Done
            })
            .or_else(|| {
                self.items
                    .iter()
                    .position(|(_, phase)| *phase == MacCallAttemptPhase::Missed)
            })
            .or_else(|| {
                self.items.iter().position(|(item, phase)| {
                    matches!(item, MacCallDeliveryKey::Ending(..))
                        && *phase == MacCallAttemptPhase::Done
                })
            })
    }

    /// Live delivery and recovery triggered by capacity only claim unseen items.
    pub fn begin(&mut self, item: MacCallDeliveryKey) -> Result<(), MacCallSkip> {
        self.check_kind(item.kind())?;
        if self.items.iter().any(|(existing, _)| existing == &item) {
            return Err(MacCallSkip::AlreadyOffered);
        }
        if self.items.len() >= MAX_SOCKET_MAC_CALL_ITEMS {
            let Some(index) = self.replacement() else {
                return Err(self.saturation.defer(MAX_SOCKET_MAC_CALL_ITEMS));
            };
            self.items.remove(index);
        }
        self.items.push((item, MacCallAttemptPhase::InFlight));
        Ok(())
    }

    /// A registration or renewal may also claim a missed delivery, even at capacity.
    pub fn begin_recovery(&mut self, item: MacCallDeliveryKey) -> Result<(), MacCallSkip> {
        self.check_kind(item.kind())?;
        if let Some((_, phase)) = self.items.iter_mut().find(|(key, _)| key == &item) {
            if *phase != MacCallAttemptPhase::Missed {
                return Err(MacCallSkip::AlreadyOffered);
            }
            *phase = MacCallAttemptPhase::InFlight;
            return Ok(());
        }
        self.begin(item)
    }

    /// Dropping an attempt without a confirmed outcome leaves its debt recoverable.
    pub fn finish(&mut self, item: &MacCallDeliveryKey) -> bool {
        self.finish_as(item, MacCallAttemptPhase::Missed)
    }

    pub fn finish_done(&mut self, item: &MacCallDeliveryKey) -> bool {
        self.finish_as(item, MacCallAttemptPhase::Done)
    }

    /// Releases an in-flight claim that could not enter the socket's typed-call queue
    /// because all pending typed-call slots were busy, and records saturation so a freed
    /// place starts recovery. Returns `true` when `have_typed_call_room` is already true
    /// (a slot freed before this call ran) and recovery should start immediately.
    ///
    /// Note: this mark is woken when another approval call finishes or settles. If all 64
    /// typed-call slots are held solely by non-approval calls (session starts, schedules,
    /// admissions), their completion does not wake the approval ledger until the next
    /// approval call finishes or token renewal runs.
    pub fn defer_for_capacity(
        &mut self,
        item: &MacCallDeliveryKey,
        have_typed_call_room: bool,
    ) -> bool {
        self.items.retain(|(existing, phase)| {
            !(existing == item
                && matches!(
                    phase,
                    MacCallAttemptPhase::InFlight | MacCallAttemptPhase::SettledInFlight
                ))
        });
        let _ = self.saturation.defer(MAX_SOCKET_MAC_CALL_ITEMS);
        if have_typed_call_room {
            self.resume_if_capacity()
        } else {
            false
        }
    }

    /// The item settled before a wire write: drop its slot and resume if capacity freed.
    pub fn finish_settled(&mut self, item: &MacCallDeliveryKey) -> bool {
        self.items.retain(|(existing, _)| existing != item);
        self.resume_if_capacity()
    }

    fn finish_as(&mut self, item: &MacCallDeliveryKey, outcome: MacCallAttemptPhase) -> bool {
        self.items.retain_mut(|(existing, phase)| {
            if existing != item {
                return true;
            }
            match phase {
                MacCallAttemptPhase::SettledInFlight => false,
                MacCallAttemptPhase::InFlight => {
                    *phase = outcome;
                    true
                }
                MacCallAttemptPhase::Missed | MacCallAttemptPhase::Done => true,
            }
        });
        self.resume_if_capacity()
    }

    /// A committed debt observation is the only authorization to forget a key.
    /// While its attempt still owns a waiter, retain the slot until it finishes.
    pub fn reclaim_settled(&mut self, item: &MacCallDeliveryKey) -> bool {
        self.items.retain_mut(|(existing, phase)| {
            if existing != item {
                return true;
            }
            match phase {
                MacCallAttemptPhase::Missed | MacCallAttemptPhase::Done => false,
                MacCallAttemptPhase::InFlight | MacCallAttemptPhase::SettledInFlight => {
                    *phase = MacCallAttemptPhase::SettledInFlight;
                    true
                }
            }
        });
        self.resume_if_capacity()
    }

    fn resume_if_capacity(&mut self) -> bool {
        (self.items.len() < MAX_SOCKET_MAC_CALL_ITEMS || self.replacement().is_some())
            && self.saturation.resume()
    }
}

#[cfg(test)]
#[path = "socket_mac_call_capabilities_test.rs"]
mod tests;
