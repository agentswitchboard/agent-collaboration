use super::*;
use hegel::generators as gs;

#[test]
fn drive_and_ownership_gate_every_program_and_load_state() {
    use ActionAvailability::{No, Yes};
    use ActionReason::{AgentCannot, NoCatalogue, NotDriver, NotLoaded, NotOwner};
    let mut reached = std::collections::BTreeMap::new();
    hegel::Hegel::new(|case| {
        let bits = case.draw(gs::integers::<u16>());
        let driver = bits & 1 != 0;
        let owner = bits & 2 != 0;
        let loaded = bits & 4 != 0;
        let program_id = (bits >> 3) & 3;
        let codex = program_id == 3;
        let state = if loaded {
            AgentLoadState::Loaded
        } else {
            AgentLoadState::NotLoaded
        };
        let program = match program_id {
            0 => AgentProgram::Claude,
            1 => AgentProgram::Cursor,
            2 => AgentProgram::Antigravity,
            _ => AgentProgram::Codex,
        };
        let fork = bits & 32 != 0;
        let compact = bits & 64 != 0;
        let attach = bits & 128 != 0;
        let report = (bits & 256 != 0).then_some(session_event_model::CapabilityReport {
            fork,
            ..Default::default()
        });
        let result = actions(
            driver,
            owner,
            program,
            state,
            report.as_ref(),
            compact,
            attach,
        );
        let yes = Yes(Confirmed);
        let drive = if driver { yes } else { No(NotDriver) };
        let own = if !driver {
            drive
        } else if owner {
            yes
        } else {
            No(NotOwner)
        };
        let live = if !driver {
            drive
        } else if codex {
            No(AgentCannot)
        } else if loaded {
            yes
        } else {
            No(NotLoaded)
        };
        assert_eq!(result.find_files, own);
        assert_eq!(
            result.change_settings,
            if own == yes && codex {
                No(NoCatalogue)
            } else {
                own
            }
        );
        let support = |allowed: bool| {
            if live == yes && !allowed {
                No(AgentCannot)
            } else {
                live
            }
        };
        assert_eq!(
            result.fork,
            if own == yes {
                support(fork && report.is_some())
            } else {
                own
            }
        );
        assert_eq!(result.compact, support(compact));
        assert_eq!(result.attach, support(attach));
        *reached
            .entry((program_id, driver, owner, loaded))
            .or_insert(0u32) += 1;
        for (n, flag) in [fork, compact, attach, report.is_some()]
            .into_iter()
            .enumerate()
        {
            *reached
                .entry((4 + u16::try_from(n).unwrap(), flag, false, false))
                .or_insert(0) += 1;
        }
    })
    .settings(hegel::Settings::new().test_cases(2048).seed(Some(138)))
    .run();
    eprintln!("ticket, load and program combinations {reached:?}");
    assert_eq!(reached.len(), 40);
    assert!(reached.into_values().all(|n| n >= 2));
}

#[test]
fn native_codex_without_a_provider_row_does_not_offer_a_folder() {
    let view = ExternalProviderSupervisor::native_codex_capabilities();
    assert_eq!(view.agent_program, AgentProgram::Codex);
    assert!(
        view.models.is_empty()
            && view.skills.is_empty()
            && view.commands.is_empty()
            && view.modes.is_empty()
    );
    assert!(view.working_directory.is_none());
    assert_eq!(
        view.can.change_settings,
        ActionAvailability::No(ActionReason::NoCatalogue)
    );
    for action in [
        view.can.attach,
        view.can.compact,
        view.can.fork,
        view.can.find_files,
    ] {
        assert_eq!(action, ActionAvailability::No(ActionReason::AgentCannot));
    }
}
