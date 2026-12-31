//! The local owning store of a direct-message lifecycle.
use crate::direct_message_rows::StoredDirectState;
use central_engine_model::{FailureRecord, ItemFailureClass};
use central_storage::{AlarmPublicationFailure, CorruptReason};
use fleet_contracts::AttachmentGeneration;
use fleet_contracts::MailDeliveryReady;
use fleet_engine::{CheckedDueFailure, CheckedDueUnit};
use fleet_machine_login::receipt_authority::RestoredReceiptBatch;
use fleet_runtime_ports::{Clock, IdSource};
use futures_util::future::BoxFuture;
use std::sync::Arc;
use workspace_ids::{CentralSessionId, MachineId, MessageId, RequestId, SessionRef};
use workspace_model::{
    ActorIdentityId, Timestamp,
    central_mail::{MessageRecord, MessageStatus, ReceiptKind, ReceiptResult, SendMessageRequest},
};

#[derive(Clone)]
pub struct DirectSendRequestKey {
    pub request_id: RequestId,
    pub digest: String,
    pub cutoff: Timestamp,
}

pub struct DirectSendLookup {
    pub request: DirectSendRequestKey,
    pub caller: Option<ActorIdentityId>,
}

pub enum RetainedDirectSend {
    Queued { message_id: MessageId },
    RefusedUnknownTarget { target: SessionRef },
}

pub enum RetainedDirectSendRead {
    Missing,
    RequestIdReused,
    Found(RetainedDirectSend),
}

pub struct AdmittedDirectSend {
    pub request: DirectSendRequestKey,
    pub caller: ActorIdentityId,
    pub send: SendMessageRequest,
    /// Stable Central session identity of the recipient when registered; `None`
    /// only for legacy unregistered-session fixtures.
    pub target_central_session_id: Option<CentralSessionId>,
    pub sent_at: Timestamp,
    pub accepted_at: Timestamp,
    pub ids: Arc<dyn IdSource>,
    /// An optional guarded transition from the session owner, committed with the Send.
    pub confirmation: Option<central_storage::GuardedStatement>,
}

/// Atomic send results exhaust the direct send's own success alternatives.
/// A wake answer cannot be constructed at this service boundary.
///
/// ```compile_fail,E0599
/// use fleet_mail::DirectSendResult;
/// let _ = DirectSendResult::WakeCancelled;
/// ```
pub enum DirectSendResult {
    Committed {
        message_id: MessageId,
        ready: MailDeliveryReady,
    },
    RetainedRefusal {
        target: SessionRef,
    },
}

/// One receipt payload bound to its validated connection, carrying the
/// offered `target_generation` so ABA (`g1 < g2 < g3`) cannot settle a later
/// attachment's offer with an earlier attachment's receipt.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MailReceiptPayload {
    pub kind: ReceiptKind,
    pub target_generation: Option<AttachmentGeneration>,
}

impl From<ReceiptKind> for MailReceiptPayload {
    fn from(kind: ReceiptKind) -> Self {
        Self {
            kind,
            target_generation: Some(AttachmentGeneration::INITIAL),
        }
    }
}

pub type RestoredMailReceiptBatch = RestoredReceiptBatch<MailReceiptPayload>;

/// An ordered batch admitted on the transaction that read its enrollment.
///
/// ```compile_fail,E0451
/// use fleet_mail::AdmittedReceiptBatch;
/// use fleet_machine_login::link_authority::ValidatedMachineConnection;
/// use fleet_runtime_ports::SyncTime;
///
/// fn admit_without_recheck<T>(transaction: &mut T, connection: ValidatedMachineConnection, applying_time: SyncTime) -> AdmittedReceiptBatch<'_, T> {
///     AdmittedReceiptBatch { transaction, connection, receipts: Vec::new().into_iter(), applying_time }
/// }
/// ```
///
/// ```compile_fail,E0599
/// use fleet_mail::RestoredMailReceiptBatch;
/// use fleet_machine_login::link_authority::ValidatedMachineConnection;
/// use workspace_ids::MessageId;
/// use workspace_model::central_mail::ReceiptKind;
///
/// fn mint_from_connection(
///     connection: ValidatedMachineConnection,
///     message_id: MessageId,
///     receipt: ReceiptKind,
/// ) {
///     let _ = RestoredMailReceiptBatch::new(connection, vec![(message_id, receipt.into())]);
/// }
/// ```
///
/// ```compile_fail,E0451
/// use fleet_mail::RestoredMailReceiptBatch;
/// use fleet_machine_login::link_authority::ValidatedMachineConnection;
/// use workspace_ids::MessageId;
/// use workspace_model::central_mail::ReceiptKind;
///
/// fn forge(connection: ValidatedMachineConnection, message_id: MessageId, receipt: ReceiptKind) {
///     let _: RestoredMailReceiptBatch = RestoredMailReceiptBatch { connection, receipts: vec![(message_id, receipt.into())] };
/// }
/// ```
///
/// ```compile_fail,E0599
/// use fleet_mail::RestoredMailReceiptBatch;
/// fn duplicate(receipt: RestoredMailReceiptBatch) {
///     let _ = receipt.clone();
/// }
/// ```
///
/// ```compile_fail,E0616
/// use fleet_mail::RestoredMailReceiptBatch;
/// use workspace_model::central_mail::ReceiptKind;
///
/// fn swap_payload(mut receipt: RestoredMailReceiptBatch, other: ReceiptKind) {
///     receipt.receipts[0].1 = other.into();
/// }
/// ```
///
/// ```compile_fail,E0382
/// use fleet_mail::AdmittedReceiptStep;
/// fn apply_twice<T>(command: AdmittedReceiptStep<'_, T>) {
///     let _ = command.into_application_with_enrollment();
///     let _ = command.into_application_with_enrollment();
/// }
/// ```
///
/// ```compile_fail,E0499
/// use fleet_mail::AdmittedReceiptBatch;
/// fn overlap<T>(batch: &mut AdmittedReceiptBatch<'_, T>) {
///     let first = batch.next_step();
///     let second = batch.next_step();
///     drop((first, second));
/// }
/// ```
///
/// ```compile_fail,E0451
/// use fleet_mail::{AdmittedReceiptStep, MailReceiptPayload};
/// use fleet_machine_login::link_authority::ValidatedMachineConnection;
/// use fleet_runtime_ports::SyncTime;
/// use workspace_ids::MessageId;
/// fn forge<T>(transaction: &mut T, connection: &ValidatedMachineConnection,
///     message_id: MessageId, receipt: MailReceiptPayload, applying_time: SyncTime) {
///     let _: AdmittedReceiptStep<'_, T> = AdmittedReceiptStep { transaction, connection, message_id, receipt, applying_time };
/// }
/// ```
///
/// ```compile_fail,E0599
/// use fleet_mail::AdmittedReceiptStep;
/// fn duplicate<T>(step: AdmittedReceiptStep<'_, T>) { let _ = step.clone(); }
/// ```
///
/// ```compile_fail,E0599
/// use fleet_mail::AdmittedReceiptBatch;
/// fn duplicate<T>(batch: AdmittedReceiptBatch<'_, T>) { let _ = batch.clone(); }
/// ```
///
/// ```compile_fail,E0277
/// use fleet_mail::AdmittedReceiptStep;
/// let _: AdmittedReceiptStep<'static, ()> = serde_json::from_str("{}").unwrap();
/// ```
///
/// ```compile_fail
/// use fleet_mail::AdmittedReceiptBatch;
/// fn escape<'loan, T: 'static>(command: AdmittedReceiptBatch<'loan, T>)
///     -> AdmittedReceiptBatch<'static, T> { command }
/// ```
///
/// ```
/// use fleet_mail::AdmittedReceiptBatch;
/// fn retain<'loan, T: 'static>(command: AdmittedReceiptBatch<'loan, T>)
///     -> AdmittedReceiptBatch<'loan, T> { command }
/// ```
///
/// ```compile_fail,E0451
/// use fleet_contracts::MachineConnectionAttachment;
/// use fleet_machine_login::link_authority::ValidatedMachineConnection;
///
/// fn forge(attachment: MachineConnectionAttachment) {
///     let _ = ValidatedMachineConnection { attachment };
/// }
/// ```
///
/// ```compile_fail,E0277
/// let _: fleet_mail::RestoredMailReceiptBatch = serde_json::from_str("{}").unwrap();
/// ```
///
/// ```compile_fail,E0277
/// use fleet_mail::AdmittedReceiptBatch;
/// use workspace_model::central_mail::ReceiptKind;
/// let _: AdmittedReceiptBatch<'static, ()> = serde_json::from_str("{}").unwrap();
/// ```
///
/// ```compile_fail,E0277
/// use fleet_machine_login::link_authority::ValidatedMachineConnection;
/// let _: ValidatedMachineConnection = serde_json::from_str("{}").unwrap();
/// ```
pub type AdmittedReceiptBatch<'loan, Transaction> =
    fleet_machine_login::receipt_authority::AdmittedReceiptBatch<
        'loan,
        Transaction,
        MailReceiptPayload,
    >;

pub type AdmittedReceiptStep<'step, Transaction> =
    fleet_machine_login::receipt_authority::AdmittedReceiptStep<
        'step,
        Transaction,
        MailReceiptPayload,
    >;

pub enum SettledReceiptOutcome {
    Applied {
        ready: Option<MailDeliveryReady>,
        retired_recipient: Option<fleet_contracts::MailClaimRetired>,
    },
    Stop(ReceiptResult),
}

pub struct SettledReceiptItem {
    pub wake_changes: Vec<fleet_contracts::WakeChange>,
    pub message_id: MessageId,
    pub outcome: SettledReceiptOutcome,
}

pub enum ApplyReceiptBatch {
    Settled(Vec<SettledReceiptItem>),
    AuthorityLapsed(fleet_contracts::mail_link::MachineLinkCloseCode),
}

pub struct DirectMark {
    pub message_id: MessageId,
    pub occurrence: Timestamp,
    pub now: Timestamp,
    pub ids: Arc<dyn IdSource>,
}

/// Proof of what the applying transaction saw before a rejected due mark.
pub struct RejectedDirectMark {
    pub(super) command: DirectMark,
    pub(super) row: StoredDirectState,
    pub(super) attempt: Option<FailureRecord>,
    pub(super) class: ItemFailureClass,
}

pub type ApplyMark = CheckedDueUnit<Box<RejectedDirectMark>>;

pub struct OwnedDirectStatus {
    pub message_id: MessageId,
    pub sender: ActorIdentityId,
    pub clock: Arc<dyn Clock>,
    pub ids: Arc<dyn IdSource>,
    /// Applied only when this sender owns the message, in the status transaction.
    pub confirmation: Option<central_storage::GuardedStatement>,
}

pub struct AppliedDirectStatus {
    pub status: MessageStatus,
    pub ready: Option<MailDeliveryReady>,
    pub retired_recipient: Option<fleet_contracts::MailClaimRetired>,
}

pub struct DirectOfferLookup {
    pub message_id: MessageId,
    pub recipient: MachineId,
    pub now: Timestamp,
}

pub struct OfferPageLookup {
    pub recipient: MachineId,
    pub after: Option<fleet_contracts::mail_link::WelcomeRawCursor>,
    pub now: Timestamp,
    /// When `Some`, restrict the page to queued rows targeting this stable Central session
    /// (used for post-reattach backlog delivery so unchanged sessions on the same machine
    /// are not re-offered).
    pub session_filter: Option<workspace_ids::CentralSessionId>,
}

#[derive(Default)]
pub struct OfferPageRead {
    pub deliveries: Vec<fleet_contracts::mail_link::WelcomeScannedDelivery>,
    pub raw_count: usize,
    pub skipped_corrupt: usize,
    pub next_cursor: Option<fleet_contracts::mail_link::WelcomeRawCursor>,
}

pub struct DirectOffer {
    pub message: MessageRecord,
    pub sender: workspace_model::ResolvedSender,
    pub cutoff: Timestamp,
    pub target_generation: Option<AttachmentGeneration>,
}

/// A local read can fail or observe corrupt state.
///
/// ```compile_fail,E0599
/// use fleet_mail::DirectReadFailure;
/// let _ = DirectReadFailure::AnswerLost;
/// ```
#[derive(Debug, thiserror::Error)]
pub enum DirectReadFailure {
    #[error("the direct-message store is unavailable")]
    Unavailable,
    #[error("corrupt direct-message data: {reason:?}")]
    Corrupt { reason: CorruptReason },
}

#[derive(Debug, thiserror::Error)]
pub enum DirectWriteFailure {
    #[error(transparent)]
    Read(#[from] DirectReadFailure),
    #[error("the transaction rolled back on a guard or constraint conflict")]
    Conflict,
    #[error("the direct-message transaction's answer was lost")]
    AnswerLost,
    #[error("the transaction could not publish its alarm: {reason:?}")]
    AlarmUnpublishable { reason: AlarmPublicationFailure },
}

/// Commands and answers for the two Central hosts. The owners lend their local
/// executor to the portable repository without exposing it to runtime callers.
pub trait DirectMessageStore: Send + Sync {
    fn read_retained_send(
        &self,
        lookup: DirectSendLookup,
    ) -> BoxFuture<'_, Result<RetainedDirectSendRead, DirectReadFailure>>;
    fn apply_direct_send(
        &self,
        send: AdmittedDirectSend,
    ) -> BoxFuture<'_, Result<DirectSendResult, DirectWriteFailure>>;
    fn apply_receipt_batch(
        &self,
        receipt: RestoredMailReceiptBatch,
        ids: Arc<dyn IdSource>,
    ) -> BoxFuture<'_, Result<ApplyReceiptBatch, DirectWriteFailure>>;
    fn apply_mark(&self, mark: DirectMark) -> BoxFuture<'_, Result<ApplyMark, CheckedDueFailure>>;
    fn charge_rejected_mark(
        &self,
        rejection: Box<RejectedDirectMark>,
        now: Timestamp,
    ) -> BoxFuture<'_, Result<Option<FailureRecord>, CheckedDueFailure>>;
    fn settle_and_read_status(
        &self,
        status: OwnedDirectStatus,
    ) -> BoxFuture<'_, Result<AppliedDirectStatus, DirectWriteFailure>>;
    fn read_offer_page(
        &self,
        page: OfferPageLookup,
    ) -> BoxFuture<'_, Result<OfferPageRead, DirectReadFailure>>;
    fn read_offer(
        &self,
        offer: DirectOfferLookup,
    ) -> BoxFuture<'_, Result<Option<DirectOffer>, DirectReadFailure>>;
}
