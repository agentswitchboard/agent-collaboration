use super::*;
use hegel::generators as gs;

#[test]
fn drive_and_ownership_gate_every_program_and_load_state() {
    use ActionAvailability::{No, Yes};
    use ActionReason::{AgentCannot, NoCatalogue, NotDriver, NotLoaded, NotOwner};
    let mut reached = [0_u32; 16];
    hegel::Hegel::new(|case| {
        let bits = case.draw(gs::integers::<u16>());
        let index = usize::from(bits & 15);
        reached[index] += 1;
        let driver = bits & 1 != 0;
        let owner = bits & 2 != 0;
        let loaded = bits & 4 != 0;
        let codex = bits & 8 != 0;
        let state = if loaded {
            AgentLoadState::Loaded
        } else {
            AgentLoadState::NotLoaded
        };
        let program = if codex {
            AgentProgram::Codex
        } else {
            AgentProgram::Claude
        };
        let report = session_event_model::CapabilityReport {
            fork: true,
            ..Default::default()
        };
        let result = actions(driver, owner, program, state, Some(&report), true, true);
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
        assert_eq!(result.fork, if own == yes { live } else { own });
        assert_eq!(result.compact, live);
        assert_eq!(result.attach, live);
    })
    .settings(hegel::Settings::new().test_cases(512).seed(Some(138)))
    .run();
    eprintln!("ticket, load and program combinations {reached:?}");
    assert!(reached.into_iter().all(|n| n >= 2));
}
