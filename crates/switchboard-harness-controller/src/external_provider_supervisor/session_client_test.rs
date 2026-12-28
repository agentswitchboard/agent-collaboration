use super::*;
use hegel::generators as gs;

#[test]
fn drive_and_ownership_gate_every_program_and_load_state() {
    use ActionAvailability::{No, Yes};
    use ActionReason::{
        AgentCannot, NoCatalogue, NotDriver, NotLoaded, NotOpen, NotOwner, RouterNotConnected,
    };
    let mut flags = std::collections::BTreeMap::new();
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
        let open = bits & 512 != 0;
        let has_record = !codex || bits & 1024 != 0;
        let has_catalogue = bits & 2048 != 0;
        let result = if has_record {
            actions(
                driver,
                owner,
                ActionFacts {
                    program,
                    open,
                    has_catalogue,
                    state,
                    fork: report.as_ref().map(|c| c.fork),
                    compact: loaded.then_some(compact),
                    attach: report.as_ref().map(|_| attach),
                },
            )
        } else {
            ExternalProviderSupervisor::native_codex_capabilities(driver, owner, open).can
        };
        let yes = Yes(Confirmed);
        let drive = if driver { yes } else { No(NotDriver) };
        let own = if driver && !owner {
            No(NotOwner)
        } else {
            drive
        };
        let live = |allowed: bool, known: bool| {
            if known && !allowed {
                No(AgentCannot)
            } else if !loaded {
                No(NotLoaded)
            } else if known && allowed {
                yes
            } else {
                No(AgentCannot)
            }
        };
        let expected = if !driver {
            [drive; 5]
        } else if codex {
            let disconnected = No(RouterNotConnected);
            let restricted = if owner { disconnected } else { own };
            [
                restricted,
                restricted,
                restricted,
                disconnected,
                disconnected,
            ]
        } else {
            let settings = if !owner {
                own
            } else if !open {
                No(NotOpen)
            } else if loaded && !has_catalogue {
                No(NoCatalogue)
            } else {
                yes
            };
            let fork = if owner {
                live(fork, report.is_some())
            } else {
                own
            };
            let (compact, attach) = if open {
                (live(compact, loaded), live(attach, report.is_some()))
            } else {
                (No(NotOpen), No(NotOpen))
            };
            [settings, own, fork, compact, attach]
        };
        assert_eq!(
            [
                result.change_settings,
                result.find_files,
                result.fork,
                result.compact,
                result.attach
            ],
            expected
        );
        *reached
            .entry((
                program_id,
                driver,
                owner,
                loaded && has_record,
                open,
                has_record,
            ))
            .or_insert(0u32) += 1;
        for (n, flag) in [fork, compact, attach, report.is_some(), has_catalogue]
            .into_iter()
            .enumerate()
        {
            *flags.entry((n, flag)).or_insert(0u32) += 1;
        }
    })
    .settings(hegel::Settings::new().test_cases(4096).seed(Some(138)))
    .run();
    eprintln!("ticket, load and program combinations {reached:?}");
    // Four programs with records x 16 combinations plus eight native Codex cases.
    assert_eq!(reached.len(), 72);
    assert_eq!(flags.len(), 10);
    assert!(flags.into_values().all(|n| n >= 2));
    assert!(reached.into_values().all(|n| n >= 2));
}

#[test]
fn native_codex_without_a_provider_row_does_not_offer_a_folder() {
    let view = ExternalProviderSupervisor::native_codex_capabilities(true, true, true);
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
        ActionAvailability::No(ActionReason::RouterNotConnected)
    );
    for action in [
        view.can.attach,
        view.can.compact,
        view.can.fork,
        view.can.find_files,
    ] {
        assert_eq!(
            action,
            ActionAvailability::No(ActionReason::RouterNotConnected)
        );
    }
}

#[test]
fn attachment_limits_distinguish_router_capacity_from_observed_support() {
    for program in [
        AgentProgram::Claude,
        AgentProgram::Cursor,
        AgentProgram::Antigravity,
    ] {
        for image in [false, true] {
            for embedded in [false, true] {
                let mut report = session_event_model::CapabilityReport::default();
                report.prompt_content.image = image;
                report.prompt_content.embedded_context = embedded;
                let limits = attachment_limits(program, Some(&report));
                assert_eq!(limits.max_bytes, 10 * 1024 * 1024);
                assert_eq!(limits.measured, program == AgentProgram::Claude && image);
                assert_eq!(limits.max_count, 32);
                let mut expected = Vec::new();
                if image {
                    expected.extend(["image/png", "image/jpeg", "image/gif", "image/webp"]);
                }
                if embedded && program != AgentProgram::Claude {
                    expected.push("application/pdf");
                }
                assert_eq!(limits.media_types, expected, "{program:?}");
            }
        }
    }
}
