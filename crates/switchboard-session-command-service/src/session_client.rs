//! Ticket admission and hand-over for the version two session tools.
use crate::{
    SessionCommandService, SessionFolder,
    command_core::{DRIVE, NotAdmitted, READ},
};
use std::sync::Arc;
use switchboard_session_calls::session_account as account;
use switchboard_session_calls::{
    ReadContractVersion, UnavailableReason,
    session_client::{
        AgentLoadState, AgentMode, AgentProgram, CapabilitiesRequest, ClientEnding, ClientReply,
        ClientSetting, SessionCapabilities, SessionChoices, SettingReason, SettingRefusal,
        SettingsChange, SettingsChangeRequest, StartOptions, StartOptionsRequest,
    },
};
use switchboard_session_payloads::side_question::{SideQuestionAction, SideQuestionReply};
use switchboard_session_ports::{GuardedReply, VerifiedReadPrincipal};
use switchboard_session_read_service::{GateBarrier, ReleaseFence, authorize_session_for};

// V2 clients on 0.1.273 deny unknown AgentMode fields until the reader rollout completes.
fn omit_v2_approval_flags(modes: &mut [AgentMode]) {
    for mode in modes {
        mode.requires_full_access_approval = false;
    }
}

fn v2_capabilities(mut capabilities: SessionCapabilities) -> SessionCapabilities {
    capabilities.current_account_label = None;
    capabilities.account_switch_supported = None;
    omit_v2_approval_flags(&mut capabilities.modes);
    capabilities
}

fn v2_start_options(mut options: StartOptions) -> StartOptions {
    for agent in &mut options.agents {
        omit_v2_approval_flags(&mut agent.modes);
    }
    options
}

fn not_open(reason: switchboard_session_payloads::CommandRefusalCode) -> bool {
    use switchboard_session_payloads::CommandRefusalCode as Code;
    matches!(
        reason,
        Code::SessionClosed | Code::SessionArchived | Code::SessionEnded
    )
}

fn refused<T>() -> ClientReply<T> {
    ClientReply::End(ClientEnding::Refused)
}

fn denied<T>(error: NotAdmitted) -> GuardedReply<ClientReply<T>> {
    GuardedReply::unfenced(match error {
        NotAdmitted::Refused => refused(),
        NotAdmitted::Unavailable(reason) => ClientReply::End(ClientEnding::Unavailable { reason }),
    })
}

impl SessionCommandService {
    fn client_reply<T>(
        &self,
        fence: ReleaseFence,
        answer: Option<T>,
    ) -> GuardedReply<ClientReply<T>> {
        let reply = match answer {
            Some(value) => ClientReply::Answer(value),
            None => ClientReply::End(ClientEnding::Unavailable {
                reason: UnavailableReason::StoreUnavailable,
            }),
        };
        GuardedReply::fenced(
            reply,
            Arc::new(GateBarrier::new(Arc::clone(&self.core.gate), fence)),
            refused(),
        )
    }

    pub(crate) async fn admit_account_options(
        &self,
        principal: &VerifiedReadPrincipal,
        request: account::SessionAccountOptionsRequest,
    ) -> GuardedReply<account::SessionAccountOptionsResponse> {
        let core = &self.core;
        if !request.read_version.supports_v3() {
            return denied(NotAdmitted::Refused);
        }
        let admitted = match core
            .admit(principal, &request.address, request.read_version, READ)
            .await
        {
            Ok(value) => value,
            Err(error) => return denied(error),
        };
        let answer = self.read_account_options(&admitted.log_key).await;
        self.client_reply(admitted.fence, answer)
    }

    pub(crate) async fn admit_switch_account(
        &self,
        principal: &VerifiedReadPrincipal,
        request: account::SessionAccountSwitchRequest,
    ) -> GuardedReply<account::SessionAccountSwitchResponse> {
        let core = &self.core;
        if !request.read_version.supports_v3()
            || !core.agent.owns_machine(principal.person_id())
            || request
                .request_id
                .parse::<workspace_ids::RequestId>()
                .is_err()
        {
            return denied(NotAdmitted::Refused);
        }
        let admitted = match core
            .admit(principal, &request.address, request.read_version, DRIVE)
            .await
        {
            Ok(value) => value,
            Err(error) => return denied(error),
        };
        let service = self.clone();
        let fence = admitted.fence.clone();
        let key = admitted.log_key;
        // A disconnected HTTP reader cannot abandon an already journaled filesystem move.
        let answer = core
            .switch_tasks
            .spawn(async move {
                let execution = service.core.switch_execution(&key);
                loop {
                    // A contender can observe the durable hold under the command lock.
                    // Never await the driver while owning that lock.
                    let driver = execution.try_lock();
                    let order = service.core.owner(&key).lock_owned().await;
                    if !service.core.gate.holds(&fence) || service.core.fork_stop.is_cancelled() {
                        return None;
                    }
                    if let Ok(_driver) = driver {
                        let result = service.submit_switch(&key, request, fence, order).await;
                        if !service.core.switch_held(&key).await {
                            service.dispatch_waiting(&key).await;
                        }
                        return result;
                    }
                    match service.concurrent_switch(&key, &request).await? {
                        std::ops::ControlFlow::Break(answer) => return Some(answer),
                        std::ops::ControlFlow::Continue(()) => {
                            drop(order);
                            tokio::select! {
                                () = service.core.fork_stop.cancelled() => return None,
                                guard = execution.lock() => drop(guard),
                            }
                        }
                    }
                }
            })
            .await
            .ok()
            .flatten();
        self.client_reply(admitted.fence, answer)
    }

    pub async fn capabilities(
        &self,
        principal: &VerifiedReadPrincipal,
        request: CapabilitiesRequest,
    ) -> GuardedReply<ClientReply<SessionCapabilities>> {
        if !request.read_version.supports_v2() {
            return denied(NotAdmitted::Refused);
        }
        let core = &self.core;
        let admitted = match core
            .admit(principal, &request.address, request.read_version, READ)
            .await
        {
            Ok(value) => value,
            Err(error) => return denied(error),
        };
        let driver = authorize_session_for(
            principal,
            admitted.head.workspace_id.as_ref(),
            &core.gate,
            DRIVE,
        )
        .is_some();
        let owner = core.agent.owns_machine(&admitted.person);
        let open = !core
            .agent
            .check_saved_state(&admitted.log_key, crate::SavedSessionCommand::Prompt)
            .await
            .is_err_and(not_open);
        let answer = core
            .agent
            .capabilities_for_client(&admitted.log_key, driver, owner, open)
            .await;
        let badge = if request.read_version.supports_v3() {
            self.read_account_options(&admitted.log_key).await
        } else {
            None
        };
        self.client_reply(
            admitted.fence,
            answer.map(|mut capabilities| {
                if request.read_version.supports_v3() {
                    capabilities.account_switch_supported =
                        Some(badge.as_ref().is_some_and(|b| b.can_switch_in_place));
                    capabilities.current_account_label = badge.and_then(|b| b.current_label);
                    capabilities
                } else {
                    v2_capabilities(capabilities)
                }
            }),
        )
    }
}

impl SessionCommandService {
    pub async fn start_options(
        &self,
        principal: &VerifiedReadPrincipal,
        request: StartOptionsRequest,
    ) -> GuardedReply<ClientReply<StartOptions>> {
        let core = &self.core;
        if !request.read_version.supports_v2() || !core.agent.owns_machine(principal.person_id()) {
            return denied(NotAdmitted::Refused);
        }
        let Some(fence) =
            authorize_session_for(principal, Some(&request.workspace_id), &core.gate, DRIVE)
        else {
            return denied(NotAdmitted::Refused);
        };
        let Ok(keys) = core.writer.recent_session_keys(&request.workspace_id).await else {
            return denied(NotAdmitted::Unavailable(
                UnavailableReason::StoreUnavailable,
            ));
        };
        let mut folders = Vec::new();
        let mut unreadable = 0;
        let candidates = keys.len();
        let mut folders_truncated = candidates == 200;
        for key in keys {
            let folder = match core.agent.working_directory(&key).await {
                SessionFolder::Available(folder) => folder,
                SessionFolder::Missing => continue,
                SessionFolder::StoreUnavailable => {
                    unreadable += 1;
                    continue;
                }
            };
            if !folders.contains(&folder) {
                if folders.len() == 50 {
                    folders_truncated = true;
                    break;
                }
                folders.push(folder);
            }
        }
        if unreadable > 0 && unreadable == candidates {
            return self.client_reply(fence, None);
        }
        let agents = core.agent.start_agents().await;
        self.client_reply(
            fence,
            Some(v2_start_options(StartOptions {
                agents,
                folders,
                folders_truncated,
            })),
        )
    }
}

impl SessionCommandService {
    pub async fn change_settings(
        &self,
        principal: &VerifiedReadPrincipal,
        request: SettingsChangeRequest,
    ) -> GuardedReply<ClientReply<SettingsChange>> {
        let first = if request.model.is_some() {
            ClientSetting::Model
        } else if request.effort.is_some() {
            ClientSetting::Effort
        } else if request.mode.is_some() {
            ClientSetting::Mode
        } else {
            return denied(NotAdmitted::Refused);
        };
        let core = &self.core;
        if !request.read_version.supports_v2() || !core.agent.owns_machine(principal.person_id()) {
            return denied(NotAdmitted::Refused);
        }
        let admitted = match core
            .admit(principal, &request.address, request.read_version, DRIVE)
            .await
        {
            Ok(value) => value,
            Err(error) => return denied(error),
        };
        let key = &admitted.log_key;
        let owner = core.owner(key);
        let _order = owner.lock().await;
        if !core.gate.holds(&admitted.fence) {
            return denied(NotAdmitted::Refused);
        }
        let Some(view) = core
            .agent
            .capabilities_for_client(key, true, true, true)
            .await
        else {
            return denied(NotAdmitted::Unavailable(
                UnavailableReason::StoreUnavailable,
            ));
        };
        let mut result = SettingsChange {
            applied: SessionChoices::default(),
            current: view.current,
            refused: None,
        };
        if view.agent_program == AgentProgram::Codex {
            result.refused = Some(SettingRefusal {
                setting: first,
                reason: SettingReason::NotOffered,
                detail: "The Router has no catalogue for Codex.".into(),
            });
        } else if let Err(reason) = core
            .agent
            .check_saved_state(key, crate::SavedSessionCommand::Prompt)
            .await
        {
            result.refused = Some(if not_open(reason) {
                SettingRefusal {
                    setting: first,
                    reason: SettingReason::NotOpen,
                    detail: "This session is not open.".into(),
                }
            } else {
                SettingRefusal {
                    setting: first,
                    reason: SettingReason::NotKnown,
                    detail: "Could not read this session's saved state.".into(),
                }
            });
        } else if request
            .mode
            .as_deref()
            .is_some_and(|mode| core.agent.needs_approval(key, mode))
        {
            result.refused = Some(SettingRefusal {
                setting: ClientSetting::Mode,
                reason: SettingReason::NeedsApproval,
                detail: "Full access requires approval in Switchboard.".into(),
            });
        } else {
            let changes = [
                (ClientSetting::Model, request.model),
                (ClientSetting::Effort, request.effort),
                (ClientSetting::Mode, request.mode),
            ];
            if !core.gate.holds(&admitted.fence) {
                return denied(NotAdmitted::Refused);
            }
            if view.state == AgentLoadState::NotLoaded {
                if matches!(
                    core.agent.restore_session(key).await,
                    crate::RestoreOutcome::Restored
                ) && let Some(loaded) = core
                    .agent
                    .capabilities_for_client(key, true, true, true)
                    .await
                    && loaded.state == AgentLoadState::Loaded
                {
                    result.current = loaded.current;
                } else {
                    result.refused = Some(SettingRefusal {
                        setting: first,
                        reason: SettingReason::NotKnown,
                        detail: "Could not load this session.".into(),
                    });
                }
            }
            for (setting, value) in changes {
                let Some(value) = value else { continue };
                if result.refused.is_some() {
                    break;
                }
                let expected_model = if setting == ClientSetting::Effort {
                    let Some(model) = result
                        .applied
                        .model
                        .clone()
                        .or_else(|| result.current.model.clone())
                    else {
                        result.refused = Some(SettingRefusal {
                            setting,
                            reason: SettingReason::NotKnown,
                            detail: "The agent has not confirmed a model.".into(),
                        });
                        break;
                    };
                    Some(model)
                } else {
                    None
                };
                if !core.gate.holds(&admitted.fence) {
                    return denied(NotAdmitted::Refused);
                }
                match core
                    .agent
                    .change_setting(
                        key,
                        &admitted.person,
                        setting,
                        value.clone(),
                        expected_model,
                    )
                    .await
                {
                    Ok(current) => {
                        let (applied, confirmed) = match setting {
                            ClientSetting::Model => (&mut result.applied.model, &current.model),
                            ClientSetting::Effort => (&mut result.applied.effort, &current.effort),
                            ClientSetting::Mode => (&mut result.applied.mode, &current.mode),
                        };
                        *applied = Some(confirmed.clone().unwrap_or(value));
                        result.current = current;
                    }
                    Err(refusal) => {
                        result.refused = Some(refusal);
                        if let Some(view) = core
                            .agent
                            .capabilities_for_client(key, true, true, true)
                            .await
                        {
                            result.current = view.current;
                        }
                        break;
                    }
                }
            }
        }
        self.client_reply(admitted.fence, Some(result))
    }
}

impl SessionCommandService {
    pub async fn find_files(
        &self,
        principal: &VerifiedReadPrincipal,
        request: switchboard_session_calls::session_client::FilesFindRequest,
    ) -> GuardedReply<ClientReply<switchboard_session_payloads::session_client::FileResults>> {
        use switchboard_session_payloads::session_client::{FileRefusal, FileResults};
        let core = &self.core;
        if !request.read_version.supports_v2() || !core.agent.owns_machine(principal.person_id()) {
            return denied(NotAdmitted::Refused);
        }
        let admitted = match core
            .admit(principal, &request.address, request.read_version, DRIVE)
            .await
        {
            Ok(value) => value,
            Err(error) => return denied(error),
        };
        let lease = self
            .searches
            .start((admitted.log_key.clone(), admitted.person));
        let folder = match core.agent.working_directory(&admitted.log_key).await {
            SessionFolder::Available(folder) => folder,
            SessionFolder::Missing => {
                return self.client_reply(
                    admitted.fence,
                    Some(FileResults::Refused {
                        refused: FileRefusal::FolderMissing,
                    }),
                );
            }
            SessionFolder::StoreUnavailable => return self.client_reply(admitted.fence, None),
        };
        if !core.gate.holds(&admitted.fence) {
            return denied(NotAdmitted::Refused);
        }
        let Some(port) = core.agent.file_search() else {
            return denied(NotAdmitted::Unavailable(
                UnavailableReason::StoreUnavailable,
            ));
        };
        let response = port
            .find_files(
                folder,
                request.query,
                request.kind,
                request.limit.into(),
                lease.cancelled.clone(),
            )
            .await;
        if lease.cancelled.load(std::sync::atomic::Ordering::Acquire) {
            return denied(NotAdmitted::Refused);
        }
        self.client_reply(admitted.fence, response)
    }
}

impl SessionCommandService {
    pub async fn side_question(
        &self,
        principal: &VerifiedReadPrincipal,
        address: workspace_ids::SessionReadAddress,
        version: ReadContractVersion,
        id: workspace_ids::RequestId,
        action: SideQuestionAction,
    ) -> GuardedReply<ClientReply<SideQuestionReply>> {
        let core = &self.core;
        if !version.supports_v2()
            || !core.agent.owns_machine(principal.person_id())
            || matches!(&action, SideQuestionAction::Ask(text)
                if text.len() > 64 * 1024 || !text.chars().any(|ch| !ch.is_whitespace() && !ch.is_control()))
        {
            return denied(NotAdmitted::Refused);
        }
        let admitted = match core.admit(principal, &address, version, DRIVE).await {
            Ok(a) => a,
            Err(e) => return denied(e),
        };
        if !core.gate.holds(&admitted.fence) {
            return denied(NotAdmitted::Refused);
        }
        let answer = core
            .agent
            .side_question(&admitted.log_key, id, action)
            .await;
        self.client_reply(admitted.fence, Some(answer))
    }
}

#[cfg(test)]
#[path = "session_client_test.rs"]
mod tests;

impl SessionCommandService {
    /// Side operations authorize even a terminal child against its original workspace.
    /// The session owner checks the private lease before returning any child data.
    pub async fn side_session(
        &self,
        principal: &VerifiedReadPrincipal,
        operation: crate::SideOperation,
    ) -> GuardedReply<ClientReply<crate::SideAnswer>> {
        let (address, version, _) = operation.target();
        let core = &self.core;
        if version != ReadContractVersion::V2 || address.machine_id != core.machine_id {
            return denied(NotAdmitted::Refused);
        }
        if !core.agent.owns_machine(principal.person_id()) {
            use switchboard_session_payloads::side_fork::{
                SideDisposeRefusalReason, SideDisposeReply, SideForkRefusalReason, SideForkReply,
                SideKeepRefusalReason, SideKeepReply, SideStatusReply,
            };
            let reply = match operation {
                crate::SideOperation::Status(_) => {
                    crate::SideAnswer::Status(SideStatusReply::Unknown {})
                }
                crate::SideOperation::Fork(_) => crate::SideAnswer::Fork(SideForkReply::Refused {
                    reason: SideForkRefusalReason::NotPermitted,
                }),
                crate::SideOperation::Keep(_) => crate::SideAnswer::Keep(SideKeepReply::Refused {
                    reason: SideKeepRefusalReason::NotFound,
                }),
                crate::SideOperation::Dispose(_) => {
                    crate::SideAnswer::Dispose(SideDisposeReply::Refused {
                        reason: SideDisposeRefusalReason::NotFound,
                    })
                }
            };
            return GuardedReply::unfenced(ClientReply::Answer(reply));
        }
        let Some(entry) = core.directory.history(&address.session_id).await else {
            return denied(NotAdmitted::Refused);
        };
        let Some(fence) = authorize_session_for(
            principal,
            entry.workspace_id.as_ref(),
            &core.gate,
            crate::command_core::READ_AND_DRIVE,
        ) else {
            return denied(NotAdmitted::Refused);
        };
        if entry.attachment_generation != address.attachment_generation || !core.gate.holds(&fence)
        {
            return denied(NotAdmitted::Refused);
        }
        let worker = core.clone();
        let person = principal.person_id().clone();
        let authorized = fence.clone();
        let service = self.clone();
        let task = core.fork_tasks.spawn(async move {
            let lane = worker.owner(&entry.log_key);
            let _guard = lane.lock().await;
            if !worker.gate.holds(&authorized) {
                return None;
            }
            let answer = tokio::select! {
                ()=worker.fork_stop.cancelled()=>None,
                answer=worker.agent.side_session(&entry.log_key,&person,operation)=>answer,
            };
            let parent_log = entry.log_key;
            if let Some(crate::SideAnswer::Fork(
                switchboard_session_payloads::side_fork::SideForkReply::Opened {
                    child,
                    workspace_id,
                    ..
                },
            )) = &answer
                && !service
                    .bind_side_log(&parent_log, child, workspace_id.clone())
                    .await
            {
                return None;
            }
            answer
        });
        self.client_reply(fence, task.await.ok().flatten())
    }
    async fn bind_side_log(
        &self,
        parent: &switchboard_session_log::SessionLogKey,
        address: &workspace_ids::SessionReadAddress,
        workspace: Option<workspace_ids::WorkspaceId>,
    ) -> bool {
        use switchboard_session_log::{SessionLogKey, SessionLogSessionInput};
        let Some((service, endpoint, _)) = parent.hub_session() else {
            return false;
        };
        let key = SessionLogKey::for_hub_session(service, endpoint, address.session_id.as_str());
        let child = crate::ForkedChild {
            parent: parent.clone(),
            child: key.clone(),
            child_session_id: address.session_id.clone(),
            workspace_id: workspace.clone(),
        };
        let Ok(Some(central)) = self.core.central.fork_binding(&child).await else {
            return false;
        };
        let Ok(head) = self
            .core
            .writer
            .ensure_session(&SessionLogSessionInput {
                session_key: key.clone(),
                agent_kind: None,
                agent_session_id: Some(address.session_id.to_string()),
            })
            .await
        else {
            return false;
        };
        if let Some(current) = head.central_session_id {
            return current == central && head.workspace_id == workspace;
        }
        matches!(
            self.core
                .writer
                .bind_registration(&key, &central, workspace.as_ref())
                .await,
            Ok(true)
        )
    }
}
