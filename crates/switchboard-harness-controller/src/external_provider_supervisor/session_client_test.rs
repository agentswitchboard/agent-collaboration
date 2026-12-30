use super::*;
use hegel::generators as gs;

#[test]
fn drive_and_ownership_gate_every_program_and_load_state() {
    use ActionAvailability::{No, Yes};
    use ActionReason::{AgentCannot, NoCatalogue, NotDriver, NotLoaded, NotOpen, NotOwner};
    let mut flags = std::collections::BTreeMap::new();
    let mut reached = std::collections::BTreeMap::new();
    hegel::Hegel::new(|case| {
        let bits = case.draw(gs::integers::<u16>());
        let driver = bits & 1 != 0;
        let owner = bits & 2 != 0;
        let loaded = bits & 4 != 0;
        let program_id = (bits >> 3) & 3;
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
            prompt_content: session_event_model::PromptContentCapabilities {
                image: attach,
                ..Default::default()
            },
            ..Default::default()
        });
        let open = bits & 512 != 0;
        let has_catalogue = bits & 2048 != 0;
        let limits = attachment_limits(program, report.as_ref());
        assert_eq!(
            limits.measured,
            matches!(program, AgentProgram::Claude | AgentProgram::Codex)
                && report.is_some()
                && attach
        );
        let result = actions(
            driver,
            owner,
            ActionFacts {
                open,
                has_catalogue,
                state,
                fork: report.as_ref().map(|c| c.fork),
                compact: loaded.then_some(compact),
                attach: report.as_ref().map(|_| !limits.media_types.is_empty()),
            },
        );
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
            .entry((program_id, driver, owner, loaded, open, has_catalogue))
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
    // Each program gets every ticket, load, open, and catalogue combination.
    assert_eq!(reached.len(), 128);
    assert_eq!(flags.len(), 10);
    assert!(flags.into_values().all(|n| n >= 2));
    assert!(reached.into_values().all(|n| n >= 2));
}

#[test]
fn codex_choices_use_each_models_efforts_and_safe_modes() {
    use provider_session_machines::{
        ModelReasoningEntry, ModelReasoningMetadata, ModelReasoningSelect, ProviderConfigOption,
        ProviderConfigValue, ProviderSettingChoice,
    };
    let choice = |value: &str| ProviderSettingChoice {
        value: value.to_owned(),
        label: value.to_uppercase(),
    };
    let descriptor = |model: &str, effort: &str| {
        ModelReasoningEntry::try_new(
            model.to_owned(),
            ModelReasoning::Select(
                ModelReasoningSelect::try_new("effort".into(), vec![choice(effort)], effort.into())
                    .unwrap(),
            ),
        )
        .unwrap()
    };
    let mut catalog = ProviderSettingsCatalog::default();
    catalog.modes = vec![choice("default"), choice("plan")];
    catalog.config_options.push(ProviderConfigOption {
        id: "model".into(),
        name: "Model".into(),
        category: Some(ProviderSettingKind::Model),
        current_value: ProviderConfigValue::Select("one".into()),
        choices: vec![choice("one"), choice("two")],
    });
    catalog.model_reasoning = ModelReasoningMetadata::Available {
        per_model_descriptors: vec![descriptor("one", "low"), descriptor("two", "high")],
    };
    let (models, modes) = choices(&catalog, Some(collaboration_protocol::ProviderKind::Codex));
    assert_eq!(models.len(), 2);
    assert_eq!(models[0].efforts, ["low"]);
    assert_eq!(models[1].efforts, ["high"]);
    assert_eq!(modes.len(), 2);
    assert_eq!(modes[0].id, "default");
    assert_eq!(modes[1].id, "plan");
    assert!(modes.iter().all(|mode| !mode.requires_full_access_approval));
}

#[test]
fn attachment_limits_distinguish_router_capacity_from_observed_support() {
    for program in [
        AgentProgram::Claude,
        AgentProgram::Cursor,
        AgentProgram::Antigravity,
        AgentProgram::Codex,
    ] {
        for image in [false, true] {
            for embedded in [false, true] {
                let mut report = session_event_model::CapabilityReport::default();
                report.prompt_content.image = image;
                report.prompt_content.embedded_context = embedded;
                let limits = attachment_limits(program, Some(&report));
                assert_eq!(limits.max_bytes, 10 * 1024 * 1024);
                assert_eq!(
                    limits.measured,
                    matches!(program, AgentProgram::Claude | AgentProgram::Codex) && image
                );
                assert_eq!(limits.max_count, 32);
                let mut expected = Vec::new();
                if image {
                    expected.extend(["image/png", "image/jpeg", "image/gif", "image/webp"]);
                }
                if embedded {
                    expected.push("application/pdf");
                }
                assert_eq!(limits.media_types, expected, "{program:?}");
            }
        }
    }
}
