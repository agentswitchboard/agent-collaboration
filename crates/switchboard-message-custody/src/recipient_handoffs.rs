//! Reads and commits for the recipient's local handover runners and inbox.

use super::{
    Arc, InboxCustodyError, RecipientInbox, RecipientSessionDirectory, SessionRef, inbox_scan,
};

impl RecipientInbox {
    pub(crate) fn recipient_directory(&self) -> Arc<dyn RecipientSessionDirectory> {
        self.directory.clone()
    }

    pub(crate) async fn writing_direct_handoffs(
        &mut self,
    ) -> Result<Vec<switchboard_machine_core_store::DirectHandoffRow>, InboxCustodyError> {
        let scan = self.store.scan_writing_direct_handoffs().await?;
        Ok(inbox_scan(scan, &mut self.operator_events))
    }

    #[cfg(test)]
    pub(crate) async fn direct_handoffs(
        &mut self,
    ) -> Result<Vec<switchboard_machine_core_store::DirectHandoffRow>, InboxCustodyError> {
        let scan = self.store.scan_direct_handoffs().await?;
        Ok(inbox_scan(scan, &mut self.operator_events))
    }

    pub(crate) async fn waiting_notice_handoffs(
        &mut self,
    ) -> Result<Vec<switchboard_machine_core_store::DirectHandoffRow>, InboxCustodyError> {
        let scan = self.store.scan_waiting_notice_handoffs().await?;
        Ok(inbox_scan(scan, &mut self.operator_events))
    }

    /// The inbox lock spans the open-set read and compare-and-set. An earlier
    /// minute's stale snapshot can therefore never reclaim these waiting rows.
    pub(crate) async fn stop_waiting_notices_for_closed_session(
        &mut self,
        target: &SessionRef,
    ) -> Result<(), crate::handover::HandoverError> {
        use crate::handover::{HandoffEvent, HandoverError, changes_for};
        use switchboard_machine_core_store::HandoffCommit;
        if target.machine_id != self.machine_id {
            return Err(InboxCustodyError::WrongMachine(target.machine_id.clone()).into());
        }
        let scan = self
            .store
            .waiting_direct_handoffs_for(target)
            .await
            .map_err(InboxCustodyError::from)?;
        let rows = inbox_scan(scan, &mut self.operator_events);
        let (changes, _) = changes_for(&rows, HandoffEvent::SessionClosed)?;
        match self.commit_direct_handoffs(target, &changes).await? {
            HandoffCommit::Committed => Ok(()),
            HandoffCommit::ChangedSinceRead => Err(HandoverError::Transition),
        }
    }

    pub(crate) async fn commit_direct_handoffs(
        &mut self,
        target: &SessionRef,
        changes: &[switchboard_machine_core_store::DirectHandoffChange],
    ) -> Result<switchboard_machine_core_store::HandoffCommit, InboxCustodyError> {
        Ok(self
            .store
            .compare_and_set_direct_handoffs(target, changes, self.clock.utc_now())
            .await?)
    }

    /// Kept board notices that have not finished their handover. A damaged row becomes an
    /// operator event and every healthy notice is still returned.
    pub(crate) async fn board_notice_handoffs(
        &mut self,
    ) -> Result<Vec<switchboard_machine_core_store::BoardNoticeHandoffRow>, InboxCustodyError> {
        let scan = self.store.scan_board_notice_handoffs().await?;
        Ok(inbox_scan(scan, &mut self.operator_events))
    }

    pub(crate) async fn waiting_board_targets(
        &mut self,
    ) -> Result<Vec<switchboard_machine_core_store::BoardNoticeTargetRow>, InboxCustodyError> {
        let expired = self
            .store
            .expire_stale_board_notices(self.clock.utc_now())
            .await?;
        inbox_scan(expired, &mut self.operator_events);
        let scan = self.store.scan_board_notice_targets().await?;
        Ok(inbox_scan(scan, &mut self.operator_events))
    }

    pub(crate) async fn board_notices_by_id(
        &mut self,
        ids: &[workspace_ids::MessageId],
    ) -> Result<Vec<switchboard_machine_core_store::BoardNoticeHandoffRow>, InboxCustodyError> {
        let scan = self.store.load_board_notice_handoffs_by_ids(ids).await?;
        Ok(inbox_scan(scan, &mut self.operator_events))
    }

    /// Commits one session's board-notice steps together or not at all, as a claim needs.
    pub(crate) async fn commit_board_notice_handoffs(
        &mut self,
        target: &SessionRef,
        changes: &[switchboard_machine_core_store::BoardNoticeHandoffChange],
    ) -> Result<switchboard_machine_core_store::HandoffCommit, InboxCustodyError> {
        #[cfg(test)]
        self.scripted_board_fault()?;
        Ok(self
            .store
            .compare_and_set_board_notice_handoffs(target, changes, self.clock.utc_now())
            .await?)
    }

    /// Settles one session's claimed board notices row by row; a row pruned or changed since
    /// its claim is skipped and every other row still settles.
    pub(crate) async fn settle_board_notice_handoffs(
        &mut self,
        target: &SessionRef,
        changes: &[switchboard_machine_core_store::BoardNoticeHandoffChange],
    ) -> Result<switchboard_machine_core_store::BoardNoticeSettlement, InboxCustodyError> {
        #[cfg(test)]
        self.scripted_board_fault()?;
        Ok(self
            .store
            .settle_board_notice_handoffs(target, changes, self.clock.utc_now())
            .await?)
    }

    #[cfg(test)]
    fn scripted_board_fault(&mut self) -> Result<(), InboxCustodyError> {
        if let Some(left) = self.board_commits_before_fault.as_mut() {
            if *left == 0 {
                self.board_commits_before_fault = None;
                return Err(InboxCustodyError::Store(
                    switchboard_machine_core_store::InboxStoreError::Corrupt {
                        message_id: "scripted store fault".to_owned(),
                        field: "board-notice commit",
                    },
                ));
            }
            *left -= 1;
        }
        Ok(())
    }

    pub(crate) async fn read_inbox(
        &mut self,
        session: &crate::inbox_read::AdmittedLocalSession,
        read: crate::inbox_read::InboxRead,
    ) -> Result<crate::inbox_read::RecipientInboxPage, crate::inbox_read::InboxReadError> {
        let target = session.address();
        let messages = match read {
            crate::inbox_read::InboxRead::Recent { limit } => {
                let scan = self
                    .store
                    .direct_inbox_messages(target, limit)
                    .await
                    .map_err(InboxCustodyError::from)?;
                inbox_scan(scan, &mut self.operator_events)
            }
            crate::inbox_read::InboxRead::Exact { message_id } => {
                let scan = self
                    .store
                    .direct_inbox_message(target, &message_id)
                    .await
                    .map_err(InboxCustodyError::from)?;
                inbox_scan(scan, &mut self.operator_events)
                    .into_iter()
                    .collect()
            }
        };
        let scan = self
            .store
            .resolved_senders(&messages)
            .await
            .map_err(InboxCustodyError::from)?;
        let senders = inbox_scan(scan, &mut self.operator_events);
        Ok(crate::inbox_read::RecipientInboxPage::new(
            messages, senders,
        ))
    }

    /// Marks the messages a session just received from its inbox as Seen and owes their
    /// receipts. The rows are read and committed under one inbox lock, so no notice claim
    /// can come between.
    pub(crate) async fn record_inbox_read(
        &mut self,
        session: &crate::inbox_read::AdmittedLocalSession,
        message_ids: &[workspace_ids::MessageId],
    ) -> Result<(), crate::handover::HandoverError> {
        use crate::handover::{HandoffEvent, HandoverError, changes_for};
        use switchboard_machine_core_store::{DirectHandoff, HandoffCommit};

        let target = session.address();
        let scan = self
            .store
            .direct_handoffs_among(target, message_ids)
            .await
            .map_err(InboxCustodyError::from)?;
        let mut rows = inbox_scan(scan, &mut self.operator_events);
        rows.retain(|row| match row.handoff {
            DirectHandoff::Waiting | DirectHandoff::NotKnown | DirectHandoff::NotSeen { .. } => {
                true
            }
            DirectHandoff::Writing { .. }
            | DirectHandoff::PendingPickup { .. }
            | DirectHandoff::NoticeRefused { .. }
            | DirectHandoff::Seen { .. } => false,
        });
        let now = self.clock.utc_now();
        let (changes, _) = changes_for(&rows, HandoffEvent::ReadBySession { now })?;
        match self.commit_direct_handoffs(target, &changes).await? {
            HandoffCommit::Committed => Ok(()),
            HandoffCommit::ChangedSinceRead => Err(HandoverError::Transition),
        }
    }
}
