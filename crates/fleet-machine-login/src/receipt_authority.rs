//! Receipt authority belongs to one restored batch and its applying loan.
use crate::{
    MachineLoginService,
    link_authority::{
        LiveAuthorityRefusal, ValidatedMachineConnection, recheck_lent_link_authority_after_read,
    },
    policy::DecisionTime,
};
use central_storage::StoreFailure;
use fleet_contracts::{MachineConnectionAttachment, mail_link::MachineLinkCloseCode};
use fleet_lent_transaction::CentralTransaction;
use fleet_runtime_ports::{CentralStore, Clock, SyncTime};
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, types::Type,
};
use workspace_ids::{MachineId, MessageId};

/// An ordered frame of restored receipts. Only a fresh Machine Login restoration can create it.
pub struct RestoredReceiptBatch<Receipt> {
    connection: ValidatedMachineConnection,
    receipts: Vec<(MessageId, Receipt)>,
}

impl<Host: CentralStore> MachineLoginService<'_, Host> {
    pub async fn restore_receipt_batch<Receipt>(
        &self,
        attachment: &MachineConnectionAttachment,
        time: DecisionTime,
        receipts: Vec<(MessageId, Receipt)>,
    ) -> Result<Result<RestoredReceiptBatch<Receipt>, LiveAuthorityRefusal>, StoreFailure> {
        Ok(self
            .restore_link(attachment, time)
            .await?
            .map(|connection| RestoredReceiptBatch {
                connection,
                receipts,
            }))
    }
}

/// An entire frame admitted by the transaction that read its current enrollment.
pub struct AdmittedReceiptBatch<'loan, Transaction, Receipt> {
    transaction: &'loan mut Transaction,
    connection: ValidatedMachineConnection,
    receipts: std::vec::IntoIter<(MessageId, Receipt)>,
    applying_time: SyncTime,
}

impl<Receipt> RestoredReceiptBatch<Receipt> {
    pub async fn admit<'loan, Transaction: CentralTransaction>(
        self,
        transaction: &'loan mut Transaction,
        clock: &dyn Clock,
    ) -> Result<
        Result<AdmittedReceiptBatch<'loan, Transaction, Receipt>, MachineLinkCloseCode>,
        StoreFailure,
    >
    where
        <Transaction::Database as Database>::Arguments: IntoArguments<Transaction::Database>,
        String: Type<Transaction::Database>
            + for<'q> Encode<'q, Transaction::Database>
            + for<'r> Decode<'r, Transaction::Database>,
        Option<String>: Type<Transaction::Database> + for<'r> Decode<'r, Transaction::Database>,
        i64: Type<Transaction::Database> + for<'r> Decode<'r, Transaction::Database>,
        for<'r> &'r str: ColumnIndex<<Transaction::Database as Database>::Row>,
    {
        let (applying_time, lapse) = recheck_lent_link_authority_after_read(
            transaction,
            self.connection.attachment_ref(),
            clock,
            CentralTransaction::after_receipt_enrollment_read,
        )
        .await?;
        match lapse {
            Some(cause) => Ok(Err(cause)),
            None => Ok(Ok(AdmittedReceiptBatch {
                transaction,
                connection: self.connection,
                receipts: self.receipts.into_iter(),
                applying_time,
            })),
        }
    }
}

impl<'loan, Transaction, Receipt> AdmittedReceiptBatch<'loan, Transaction, Receipt> {
    /// Each item borrows the same transaction until the item is consumed.
    pub fn next_step(&mut self) -> Option<AdmittedReceiptStep<'_, Transaction, Receipt>> {
        let (message_id, receipt) = self.receipts.next()?;
        Some(AdmittedReceiptStep {
            transaction: self.transaction,
            connection: &self.connection,
            message_id,
            receipt,
            applying_time: self.applying_time,
        })
    }

    /// Settle the previous item's wake before reading the next item.
    pub fn transaction_mut(&mut self) -> &mut Transaction {
        self.transaction
    }
}

pub struct AdmittedReceiptStep<'step, Transaction, Receipt> {
    transaction: &'step mut Transaction,
    connection: &'step ValidatedMachineConnection,
    message_id: MessageId,
    receipt: Receipt,
    applying_time: SyncTime,
}

impl<'loan, Transaction, Receipt> AdmittedReceiptStep<'loan, Transaction, Receipt> {
    /// Consume the admission, returning both the validated machine ID and enrollment ID.
    pub fn into_application_with_enrollment(
        self,
    ) -> (
        &'loan mut Transaction,
        MachineId,
        fleet_identity_protocol::EnrollmentId,
        MessageId,
        Receipt,
        SyncTime,
    ) {
        (
            self.transaction,
            self.connection.machine_id().clone(),
            self.connection.enrollment_id().clone(),
            self.message_id,
            self.receipt,
            self.applying_time,
        )
    }
}
