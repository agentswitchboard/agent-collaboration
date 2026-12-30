//! Project a live owner's confirmed values and this run's advertised choices.
use super::{ExternalProviderSupervisor, provider_settings_control::snapshot_settings};
use provider_session_machines::{
    ModelReasoning, ProviderSettingKind, ProviderSettingsCatalog,
    session_lifecycle_machine::SessionLifecycle,
};
use session_event_model::{SkillSourceError, SkillView};
use switchboard_session_payloads::session_client::{
    ActionAvailability, ActionReason, AgentCommand, AgentEndpoint, AgentLoadState, AgentMode,
    AgentModel, AgentProgram, AgentSkill, AttachmentLimits, AttachmentMediaType, Catalogue,
    Confirmed, SessionActions, SessionCapabilities, SessionChoices, SkillsNote, StartAgent,
};
use switchboard_session_store_contracts::{ManagedEndpoint, ProviderSessionRecord, StoredHarness};

fn program(endpoint: &collaboration_protocol::EndpointRef) -> Option<AgentProgram> {
    Some(
        match ManagedEndpoint::parse(&String::from(endpoint.endpoint_id.clone()))?
            .expected_harness()
        {
            StoredHarness::Claude => AgentProgram::Claude,
            StoredHarness::Cursor => AgentProgram::Cursor,
            StoredHarness::Antigravity => AgentProgram::Antigravity,
            StoredHarness::Codex => AgentProgram::Codex,
        },
    )
}

pub(super) fn choices(
    catalog: &ProviderSettingsCatalog,
    provider: Option<collaboration_protocol::ProviderKind>,
) -> (Vec<AgentModel>, Vec<AgentMode>) {
    let select = |kind| {
        catalog
            .config_option(kind)
            .map(|o| o.choices.as_slice())
            .unwrap_or_default()
    };
    let modes = catalog
        .config_option(ProviderSettingKind::Mode)
        .map_or(catalog.modes.as_slice(), |o| o.choices.as_slice())
        .iter()
        .map(|row| AgentMode {
            requires_full_access_approval: provider
                .is_some_and(|p| collaboration_contracts::is_full_access_mode(p, &row.value)),
            id: row.value.clone(),
            name: row.label.clone(),
        })
        .collect();
    let current = catalog.effective_settings().model;
    let models = select(ProviderSettingKind::Model)
        .iter()
        .map(|row| {
            let efforts = match catalog.model_reasoning.for_model(&row.value) {
                ModelReasoning::Select(control) => {
                    control.choices().iter().map(|c| c.value.clone()).collect()
                }
                ModelReasoning::Unknown(_) if current.as_ref() != Some(&row.value) => Vec::new(),
                ModelReasoning::Unknown(_) => select(ProviderSettingKind::Effort)
                    .iter()
                    .map(|c| c.value.clone())
                    .collect(),
            };
            AgentModel {
                id: row.value.clone(),
                name: row.label.clone(),
                efforts,
            }
        })
        .collect();
    (models, modes)
}

struct ActionFacts {
    program: AgentProgram,
    open: bool,
    has_catalogue: bool,
    state: AgentLoadState,
    fork: Option<bool>,
    compact: Option<bool>,
    attach: Option<bool>,
}

fn actions(driver: bool, owner: bool, facts: ActionFacts) -> SessionActions {
    use ActionAvailability::{No, Yes};
    use ActionReason::{
        AgentCannot, NoCatalogue, NotDriver, NotLoaded, NotOpen, NotOwner, RouterNotConnected,
    };
    let codex = facts.program == AgentProgram::Codex;
    let available = |owner_only: bool, needs_open: bool, reason: Option<ActionReason>| {
        if !driver {
            No(NotDriver)
        } else if owner_only && !owner {
            No(NotOwner)
        } else if codex {
            No(RouterNotConnected)
        } else if needs_open && !facts.open {
            No(NotOpen)
        } else {
            reason.map_or(Yes(Confirmed), No)
        }
    };
    let live = |support: Option<bool>| {
        if support == Some(false) {
            Some(AgentCannot)
        } else if facts.state == AgentLoadState::NotLoaded {
            Some(NotLoaded)
        } else {
            (support != Some(true)).then_some(AgentCannot)
        }
    };
    SessionActions {
        change_settings: available(
            true,
            true,
            (facts.state == AgentLoadState::Loaded && !facts.has_catalogue).then_some(NoCatalogue),
        ),
        find_files: available(true, false, None),
        fork: available(true, false, live(facts.fork)),
        compact: available(false, true, live(facts.compact)),
        attach: available(false, true, live(facts.attach)),
    }
}

fn attachment_limits(
    program: AgentProgram,
    report: Option<&session_event_model::CapabilityReport>,
) -> AttachmentLimits {
    let media_types = AttachmentMediaType::ALL
        .into_iter()
        .filter(|media| {
            report.is_some_and(|cap| match media {
                AttachmentMediaType::Pdf => cap.prompt_content.embedded_context,
                _ => cap.prompt_content.image,
            })
        })
        .map(|media| media.as_str().to_owned())
        .collect();
    AttachmentLimits {
        media_types,
        max_bytes: switchboard_session_payloads::session_client::MAX_ATTACHMENT_BYTES,
        measured: program == AgentProgram::Claude
            && report.is_some_and(|cap| cap.prompt_content.image),
        max_count: 32,
    }
}

impl ExternalProviderSupervisor {
    /// Missing evidence cannot establish that a live agent refuses a file.
    pub fn live_attachment_limits(
        &self,
        target: &collaboration_protocol::SessionRef,
    ) -> Option<AttachmentLimits> {
        let agent_program = program(&target.endpoint)?;
        let owner = self.owner_session_snapshot(target)?;
        if !matches!(owner.lifecycle, SessionLifecycle::Live { .. }) {
            return None;
        }
        owner
            .projection
            .capabilities
            .as_ref()
            .map(|report| attachment_limits(agent_program, Some(report)))
    }

    #[must_use]
    pub fn native_codex_capabilities(driver: bool, owner: bool, open: bool) -> SessionCapabilities {
        SessionCapabilities {
            agent_program: AgentProgram::Codex,
            state: AgentLoadState::NotLoaded,
            agent_version: None,
            working_directory: None,
            current: SessionChoices::default(),
            models: vec![],
            modes: vec![],
            skills: vec![],
            commands: vec![],
            skills_note: None,
            attachments: attachment_limits(AgentProgram::Codex, None),
            can: actions(
                driver,
                owner,
                ActionFacts {
                    program: AgentProgram::Codex,
                    open,
                    has_catalogue: false,
                    state: AgentLoadState::NotLoaded,
                    fork: None,
                    compact: None,
                    attach: None,
                },
            ),
        }
    }

    pub async fn client_capabilities(
        &self,
        record: ProviderSessionRecord,
        driver: bool,
        owner: bool,
        open: bool,
    ) -> Option<SessionCapabilities> {
        let target = &record.target;
        let agent_program = program(&target.endpoint)?;
        let agent_version = self
            .inner
            .for_session(target)
            .and_then(|binding| binding.identity.runtime.runtime_version.clone())
            .map(String::from);
        let snapshot = self
            .owner_session_snapshot(target)
            .filter(|s| matches!(s.lifecycle, SessionLifecycle::Live { .. }));
        let state = if snapshot.is_some() {
            AgentLoadState::Loaded
        } else {
            AgentLoadState::NotLoaded
        };
        let current = snapshot.as_ref().map_or_else(
            || SessionChoices {
                mode: record.resume.requested_mode,
                model: record.resume.requested_model,
                effort: record.resume.requested_effort,
            },
            |s| {
                let values = snapshot_settings(s);
                SessionChoices {
                    model: values.model,
                    effort: values.effort,
                    mode: values.mode,
                }
            },
        );
        let mut skills = Vec::new();
        let mut commands = Vec::new();
        let mut skills_note = None;
        let mut compact = false;
        let mut catalog = None;
        let report = snapshot
            .as_ref()
            .and_then(|s| s.projection.capabilities.as_ref());
        if let Some(live) = &snapshot {
            catalog = self.owner_session_catalog(target).await;
            compact = self.supports_compaction(target).await;
            let projection = &live.projection;
            match &projection.skills {
                SkillView::Available {
                    skills: rows,
                    errors,
                } => {
                    skills = rows
                        .iter()
                        .map(|row| AgentSkill {
                            name: row.invocation_name.as_str().to_owned(),
                            description: row.description.clone(),
                        })
                        .collect();
                    if !errors.is_empty() {
                        skills_note = Some(SkillsNote::Unreadable);
                    }
                }
                SkillView::Unavailable(SkillSourceError::UnestablishedClassification) => {
                    skills_note = Some(SkillsNote::AgentDoesNotTellThemApart)
                }
                SkillView::Unavailable(_) => skills_note = Some(SkillsNote::Unreadable),
                SkillView::Unknown => {}
            }
            commands = projection
                .offered_commands
                .iter()
                .map(|row| AgentCommand {
                    name: row.name.clone(),
                    description: row.description.clone(),
                    input_hint: row.input_hint.clone(),
                })
                .collect();
        }
        let attachments = attachment_limits(agent_program, report);
        let (models, modes) = catalog
            .as_ref()
            .map(|catalog| choices(catalog, self.provider_kind_for(&target.endpoint)))
            .unwrap_or_default();
        let can = actions(
            driver,
            owner,
            ActionFacts {
                program: agent_program,
                open,
                has_catalogue: !models.is_empty() || !modes.is_empty(),
                state,
                fork: report.map(|c| c.fork),
                compact: snapshot.as_ref().map(|_| compact),
                attach: report.map(|_| !attachments.media_types.is_empty()),
            },
        );
        Some(SessionCapabilities {
            agent_program,
            agent_version,
            working_directory: Some(String::from(record.working_directory)),
            state,
            current,
            models,
            modes,
            skills,
            commands,
            skills_note,
            attachments,
            can,
        })
    }
}

impl ExternalProviderSupervisor {
    pub(super) fn observe_client_catalogs(&self) {
        for endpoint in self.inner.endpoints.keys() {
            self.install_owner_snapshot_observer(
                endpoint,
                std::sync::Arc::new(CatalogObserver {
                    endpoint: endpoint.clone(),
                    latest: self.inner.latest_catalogs.clone(),
                }),
            );
        }
    }

    pub fn has_live_owner(&self, endpoint: &collaboration_protocol::EndpointRef, id: &str) -> bool {
        let Ok(session_id) = id.to_owned().try_into() else {
            return false;
        };
        let target = collaboration_protocol::SessionRef {
            endpoint: endpoint.clone(),
            session_id,
        };
        self.owner_session_snapshot(&target)
            .is_some_and(|s| matches!(s.lifecycle, SessionLifecycle::Live { .. }))
    }

    pub fn client_start_agents(&self) -> Vec<StartAgent> {
        let latest = self
            .inner
            .latest_catalogs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let mut agents: Vec<_> = self
            .inner
            .endpoints
            .iter()
            .filter_map(|(endpoint, entry)| {
                if !entry.is_active() {
                    return None;
                }
                let agent_program = program(endpoint)?;
                let catalog = latest.get(endpoint);
                let (models, modes) = catalog
                    .map(|catalog| choices(catalog, self.provider_kind_for(endpoint)))
                    .unwrap_or_default();
                Some(StartAgent {
                    agent_program,
                    endpoint: AgentEndpoint {
                        service_id: String::from(endpoint.service_id.clone()),
                        endpoint_id: String::from(endpoint.endpoint_id.clone()),
                    },
                    modes,
                    models,
                    catalogue: if catalog.is_some() {
                        Catalogue::LastSeen
                    } else {
                        Catalogue::None
                    },
                })
            })
            .collect();
        agents.sort_by(|a, b| a.endpoint.endpoint_id.cmp(&b.endpoint.endpoint_id));
        agents
    }
}

#[cfg(test)]
#[path = "session_client_test.rs"]
mod tests;

struct CatalogObserver {
    endpoint: collaboration_protocol::EndpointRef,
    latest: std::sync::Arc<
        std::sync::Mutex<
            std::collections::HashMap<collaboration_protocol::EndpointRef, ProviderSettingsCatalog>,
        >,
    >,
}
impl crate::session_owner_door::SessionOwnerSnapshotObserver for CatalogObserver {
    fn observe(
        &self,
        _: &str,
        _: u64,
        previous: &provider_session_machines::session_owner::SessionSnapshot,
        current: &provider_session_machines::session_owner::SessionSnapshot,
    ) {
        if matches!(current.lifecycle, SessionLifecycle::Live { .. })
            && (previous.lifecycle != current.lifecycle
                || previous.settings_catalogue != current.settings_catalogue)
            && let Some(catalog) = &current.settings_catalogue
        {
            self.latest
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .insert(self.endpoint.clone(), catalog.as_ref().clone());
        }
    }
}
