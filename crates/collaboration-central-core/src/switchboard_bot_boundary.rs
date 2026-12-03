//! Live CentralObject enforcement helpers for Switchboard bots (`actor_switchboard_bots`)
//! sharing the exact DEL-01 workspace boundary and bilateral `W <-> W2` three-checkpoint rules
//! (`workspace-collaboration/DEL-02`, `R3`, `M2`, `D2`).
//!
//! Every checkpoint loads the full decoded `actor_switchboard_bots` row (joined against
//! `actor_identities` to reject corrupt `actor_kind`, `harness_kind`, or `bot_state` with
//! `StoreFailure::Corrupt`), reads live `workspace_collaborations` and `workspace_shared_threads`
//! (verifying `collaboration_id` and owning-workspace relation parents via DEL-01's shared
//! helpers), and delegates the admission decision exclusively to
//! `workspace_rules::switchboard_bot_rules`.
use crate::WorkspaceRuntime;
use crate::switchboard_bot_store as bot_store;
use crate::workspace_collaboration_checkpoints::{
    ResolvedNoticeResource, classify_resource_visibility, read_bilateral_record_if_cross,
    read_bilateral_status_if_cross, resolve_cross_workspace_resource,
};
use crate::workspace_collaboration_store as collab_store;
use central_storage::StoreFailure;
use fleet_runtime::FleetRuntime;
use fleet_runtime_ports::{CentralStore, WorkspaceStores};
use workspace_ids::{SessionRef, SwitchboardBotId, ThreadId, WorkspaceId};
use workspace_model::ItemRef;
use workspace_model::switchboard_bot_wire::SwitchboardBotView;
use workspace_rules::switchboard_bot_rules::{
    SwitchboardBotDirectSendCheck, SwitchboardBotMailDeliveryCheck, SwitchboardBotNoticeCheck,
    SwitchboardBotWorkspaceAccessCheck, admit_switchboard_bot_direct_send,
    admit_switchboard_bot_mail_delivery, admit_switchboard_bot_notice_fanout,
    admit_switchboard_bot_workspace_access,
};
use workspace_rules::workspace_collaboration_checkpoints::{
    BilateralCollaborationStatus, DirectSendEnqueueDecision, MailDeliveryDecision,
    MailDeliveryScope, WorkspaceDrainNoticeDecision,
};

/// Live Central check: may `bot_id` access `target_workspace_id`?
/// Home workspace `W` is admitted while the bot is `Active` and refused if `Revoked`.
/// Peer workspace `W2` requires BOTH `bot.state == Active` AND active bilateral `W <-> W2`.
pub(crate) async fn admit_switchboard_bot_workspace_access_held<Host: CentralStore>(
    host: &Host,
    bot_id: &SwitchboardBotId,
    target_workspace_id: &WorkspaceId,
) -> Result<bool, StoreFailure> {
    let Some(bot) = bot_store::read_switchboard_bot_by_id(host, bot_id).await? else {
        return Ok(false);
    };
    let bilateral_state =
        read_bilateral_status_if_cross(host, bot.workspace_id(), target_workspace_id).await?;
    let decision = admit_switchboard_bot_workspace_access(&SwitchboardBotWorkspaceAccessCheck {
        bot_home_workspace_id: bot.workspace_id().clone(),
        bot_state: bot.state(),
        target_workspace_id: target_workspace_id.clone(),
        bilateral_state,
    });
    Ok(matches!(decision, DirectSendEnqueueDecision::Admitted))
}

/// Live Central Checkpoint 1: may `bot_id` enqueue a direct send targeting `recipient`?
/// Reads live `actor_switchboard_bots`, live recipient session home workspace, live recipient
/// `login_machine_allowances` (never hardcoded), and live bilateral `W <-> W2` status.
/// Fails closed (`Ok(None)`) when the bot or recipient session is unregistered, revoked,
/// withdrawn, or lacks active bilateral authorization.
pub(crate) async fn admit_switchboard_bot_direct_send_to_session_held<Host: CentralStore>(
    host: &Host,
    bot_id: &SwitchboardBotId,
    recipient: &SessionRef,
) -> Result<Option<SwitchboardBotView>, StoreFailure> {
    let Some(bot) = bot_store::read_switchboard_bot_by_id(host, bot_id).await? else {
        return Ok(None);
    };
    let Some(recipient_workspace_id) =
        collab_store::read_session_home_workspace(host, recipient).await?
    else {
        return Ok(None);
    };
    let recipient_allowance = collab_store::read_machine_workspace_allowance(
        host,
        &recipient.machine_id,
        &recipient_workspace_id,
    )
    .await?;
    let bilateral_state =
        read_bilateral_status_if_cross(host, bot.workspace_id(), &recipient_workspace_id).await?;
    let decision = admit_switchboard_bot_direct_send(&SwitchboardBotDirectSendCheck {
        bot_home_workspace_id: bot.workspace_id().clone(),
        bot_state: bot.state(),
        peer_workspace_id: recipient_workspace_id,
        peer_allowance: recipient_allowance,
        bilateral_state,
    });
    Ok(matches!(decision, DirectSendEnqueueDecision::Admitted).then_some(bot))
}

/// Live Central Checkpoint 2: may a notice for `(source_workspace_id, item, thread_id)` fan out
/// to `bot_id`? Uses DEL-01's exact strict item-kind + workspace parent classifier and
/// `workspace_shared_threads.collaboration_id` match.
pub(crate) async fn admit_switchboard_bot_notice_fanout_held<
    Host: CentralStore,
    Stores: WorkspaceStores,
>(
    execution: &FleetRuntime<Host, Stores>,
    source_workspace_id: &WorkspaceId,
    bot_id: &SwitchboardBotId,
    thread_id: Option<&ThreadId>,
    item: &ItemRef,
) -> Result<bool, StoreFailure> {
    let host = execution.statement_host();
    let Some(bot) = bot_store::read_switchboard_bot_by_id(host, bot_id).await? else {
        return Ok(false);
    };
    let (bilateral_state, collaboration_id) =
        read_bilateral_record_if_cross(host, source_workspace_id, bot.workspace_id()).await?;
    let resource = classify_resource_visibility(
        execution,
        source_workspace_id,
        bot.workspace_id(),
        collaboration_id.as_ref(),
        thread_id,
        item,
    )
    .await?;
    let decision = admit_switchboard_bot_notice_fanout(&SwitchboardBotNoticeCheck {
        source_workspace_id: source_workspace_id.clone(),
        bot_home_workspace_id: bot.workspace_id().clone(),
        bot_state: bot.state(),
        bilateral_state,
        resource,
    });
    Ok(matches!(decision, WorkspaceDrainNoticeDecision::Fanout))
}

/// Live Central Checkpoint 3: may an in-flight direct message (`notice_item == None`) or
/// workspace notice (`notice_item == Some((item, thread_id))`) from `origin_workspace_id` be
/// delivered to `bot_id`?
pub(crate) async fn admit_switchboard_bot_mail_delivery_held<
    Host: CentralStore,
    Stores: WorkspaceStores,
>(
    execution: &FleetRuntime<Host, Stores>,
    origin_workspace_id: &WorkspaceId,
    bot_id: &SwitchboardBotId,
    notice_item: Option<(&ItemRef, Option<&ThreadId>)>,
) -> Result<bool, StoreFailure> {
    let host = execution.statement_host();
    let Some(bot) = bot_store::read_switchboard_bot_by_id(host, bot_id).await? else {
        return Ok(false);
    };
    let bot_home_workspace_id = bot.workspace_id().clone();
    let bot_state = bot.state();

    match notice_item {
        None => {
            let bilateral_state =
                read_bilateral_status_if_cross(host, origin_workspace_id, &bot_home_workspace_id)
                    .await?;
            let decision = admit_switchboard_bot_mail_delivery(&SwitchboardBotMailDeliveryCheck {
                origin_workspace_id: origin_workspace_id.clone(),
                bot_home_workspace_id,
                bot_state,
                bilateral_state,
                scope: MailDeliveryScope::DirectMessage,
            });
            Ok(matches!(decision, MailDeliveryDecision::Deliver))
        }
        Some((item, thread_id)) => {
            if origin_workspace_id == &bot_home_workspace_id {
                let decision =
                    admit_switchboard_bot_mail_delivery(&SwitchboardBotMailDeliveryCheck {
                        origin_workspace_id: origin_workspace_id.clone(),
                        bot_home_workspace_id,
                        bot_state,
                        bilateral_state: BilateralCollaborationStatus::Absent,
                        scope: MailDeliveryScope::DirectMessage,
                    });
                return Ok(matches!(decision, MailDeliveryDecision::Deliver));
            }
            let ResolvedNoticeResource::Thread(resolved_thread_id) =
                resolve_cross_workspace_resource(execution, origin_workspace_id, item, thread_id)
                    .await?
            else {
                return Ok(false);
            };
            let (bilateral_state, collaboration_id) =
                read_bilateral_record_if_cross(host, origin_workspace_id, &bot_home_workspace_id)
                    .await?;
            let invitation_still_active =
                collab_store::verify_shared_thread_invitation_for_collaboration(
                    host,
                    origin_workspace_id,
                    resolved_thread_id,
                    &bot_home_workspace_id,
                    collaboration_id.as_ref(),
                )
                .await?;
            let decision = admit_switchboard_bot_mail_delivery(&SwitchboardBotMailDeliveryCheck {
                origin_workspace_id: origin_workspace_id.clone(),
                bot_home_workspace_id,
                bot_state,
                bilateral_state,
                scope: MailDeliveryScope::SharedThreadNotice {
                    thread_id: resolved_thread_id.clone(),
                    invitation_still_active,
                },
            });
            Ok(matches!(decision, MailDeliveryDecision::Deliver))
        }
    }
}

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    /// Live Central workspace-access check for a Switchboard bot under the central turn.
    pub async fn admit_switchboard_bot_workspace_access(
        &self,
        bot_id: &SwitchboardBotId,
        target_workspace_id: &WorkspaceId,
    ) -> Result<bool, StoreFailure> {
        let _turn = self.execution.take_central_turn().await;
        admit_switchboard_bot_workspace_access_held(
            self.execution.statement_host(),
            bot_id,
            target_workspace_id,
        )
        .await
    }

    /// Live Central Checkpoint 1 direct-send check for a Switchboard bot targeting a registered
    /// recipient session under the central turn (reads live recipient machine workspace allowance).
    pub async fn admit_switchboard_bot_direct_send_to_session(
        &self,
        bot_id: &SwitchboardBotId,
        recipient: &SessionRef,
    ) -> Result<bool, StoreFailure> {
        let _turn = self.execution.take_central_turn().await;
        Ok(admit_switchboard_bot_direct_send_to_session_held(
            self.execution.statement_host(),
            bot_id,
            recipient,
        )
        .await?
        .is_some())
    }

    /// Live Central Checkpoint 2 notice-fanout check for a Switchboard bot under the central turn.
    pub async fn admit_switchboard_bot_notice_fanout(
        &self,
        source_workspace_id: &WorkspaceId,
        bot_id: &SwitchboardBotId,
        thread_id: Option<&ThreadId>,
        item: &ItemRef,
    ) -> Result<bool, StoreFailure> {
        let _turn = self.execution.take_central_turn().await;
        admit_switchboard_bot_notice_fanout_held(
            &self.execution,
            source_workspace_id,
            bot_id,
            thread_id,
            item,
        )
        .await
    }

    /// Live Central Checkpoint 3 mail-delivery check for a Switchboard bot under the central turn.
    pub async fn admit_switchboard_bot_mail_delivery(
        &self,
        origin_workspace_id: &WorkspaceId,
        bot_id: &SwitchboardBotId,
        notice_item: Option<(&ItemRef, Option<&ThreadId>)>,
    ) -> Result<bool, StoreFailure> {
        let _turn = self.execution.take_central_turn().await;
        admit_switchboard_bot_mail_delivery_held(
            &self.execution,
            origin_workspace_id,
            bot_id,
            notice_item,
        )
        .await
    }
}
