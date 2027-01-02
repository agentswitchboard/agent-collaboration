use super::*;

const REQUEST_ID: &str = "019f0000-0000-7000-8000-00000000c101";
const OPERATION_ID: &str = "019f0000-0000-7000-8000-00000000c102";
const SESSION_ID: &str = "019f0000-0000-7000-8000-00000000c103";

fn parse(arguments: &[&str]) -> Result<CentralCommand, super::super::CentralCommandError> {
    CentralCommand::parse(arguments.iter().map(OsString::from).collect())
}

#[test]
fn approval_list_filters_and_read_share_the_target_and_json_arguments() {
    let output = ApprovalOutput {
        fleet: FleetTargetArguments {
            target: Some("fleet.json".into()),
            router_root: None,
        },
        json: true,
    };
    let session: CentralSessionId = SESSION_ID.parse().unwrap();
    for (flags, filter, session_id) in [
        (&[][..], ApprovalListFilter::Waiting, None),
        (&["--all"][..], ApprovalListFilter::All, None),
        (
            &["--session-id", SESSION_ID][..],
            ApprovalListFilter::Waiting,
            Some(session.clone()),
        ),
        (
            &["--all", "--session-id", SESSION_ID][..],
            ApprovalListFilter::All,
            Some(session),
        ),
    ] {
        let mut args = vec!["approvals", "list", "--target", "fleet.json", "--json"];
        args.extend_from_slice(flags);
        assert_eq!(
            parse(&args).unwrap(),
            CentralCommand::Approvals(ApprovalCommand::List {
                output: output.clone(),
                filter,
                session_id,
            })
        );
    }
    for malformed in ["", "not-a-session", "019f0000-0000-4000-8000-00000000c103"] {
        assert!(parse(&["approvals", "list", "--session-id", malformed]).is_err());
    }
    assert_eq!(
        parse(&[
            "approvals",
            "read",
            "--target",
            "fleet.json",
            REQUEST_ID,
            "--json"
        ])
        .unwrap(),
        CentralCommand::Approvals(ApprovalCommand::Read {
            output,
            request_id: REQUEST_ID.parse().unwrap()
        })
    );
}

#[test]
fn approval_decide_accepts_exactly_one_offered_option() {
    // Arrange
    let base = ["approvals", "decide", "--target", "fleet.json", REQUEST_ID];
    let mut args = base.to_vec();
    args.extend(["--option", "1", "--operation", OPERATION_ID, "--json"]);

    // Act
    let CentralCommand::Approvals(ApprovalCommand::Decide(parsed)) = parse(&args).unwrap() else {
        panic!("expected approval decide arguments");
    };

    // Assert
    assert_eq!(
        parsed.answer(),
        Answer::Approval {
            option_id: OfferedOptionId::new(1).unwrap()
        }
    );
    assert_eq!(parsed.operation_id, Some(OPERATION_ID.parse().unwrap()));
    assert!(parsed.output.json);

    // The retired held-call flags are refused (`initiative/D120`).
    for flags in [
        &[][..],
        &["--allow"],
        &["--decline"],
        &["--option", "1", "--allow"],
        &["--option", "1", "--option", "2"],
        &["--option", "0"],
        &["--option", "256"],
        &["--option", "1", "--operation", "not-a-request-id"],
        &["--question", "yes"],
        &["--question-json", "{}"],
        &["--question-json", "invalid"],
        &["--decline-question", "--option", "1"],
        &[
            "--decline-question",
            "--question-json",
            r#"{"kind":"declined"}"#,
        ],
        &["--option", "2", "--question-json", r#"{"kind":"declined"}"#],
    ] {
        let mut args = base.to_vec();
        args.extend_from_slice(flags);
        assert!(parse(&args).is_err(), "accepted invalid choice {flags:?}");
    }
}

#[test]
fn owner_decision_cli_binds_read_and_record_to_the_proposal_key() {
    let entry_id: WorkLogEntryId = REQUEST_ID.parse().unwrap();
    for (verb, request) in [
        (
            "read-owner-decision",
            OwnerDecisionRequest::Read {
                entry_id: entry_id.clone(),
            },
        ),
        (
            "record-owner-decision",
            OwnerDecisionRequest::Record { entry_id },
        ),
    ] {
        assert_eq!(
            parse(&[
                "approvals",
                verb,
                "--target",
                "fleet.json",
                REQUEST_ID,
                "--json"
            ])
            .unwrap(),
            CentralCommand::Approvals(ApprovalCommand::OwnerDecision {
                output: ApprovalOutput {
                    fleet: FleetTargetArguments {
                        target: Some("fleet.json".into()),
                        router_root: None
                    },
                    json: true,
                },
                request,
            }),
        );
        assert!(parse(&["approvals", verb, "not-an-entry-id"]).is_err());
    }
}

#[test]
fn workspace_create_parses_target_name_optional_description_and_json_while_keeping_workspaces() {
    let fleet = || FleetTargetArguments {
        target: Some("fleet.json".into()),
        router_root: None,
    };
    assert_eq!(
        parse(&["workspaces", "--target", "fleet.json"]).unwrap(),
        CentralCommand::Workspaces(WorkspacesListArguments {
            fleet: fleet(),
            json: false,
            watch: false,
        })
    );

    assert_eq!(
        parse(&["workspaces", "--target", "fleet.json", "--json"]).unwrap(),
        CentralCommand::Workspaces(WorkspacesListArguments {
            fleet: fleet(),
            json: true,
            watch: false,
        })
    );

    assert_eq!(
        parse(&["workspaces", "--target", "fleet.json", "--watch"]).unwrap(),
        CentralCommand::Workspaces(WorkspacesListArguments {
            fleet: fleet(),
            json: false,
            watch: true,
        })
    );

    assert!(
        parse(&["workspaces", "--target", "fleet.json", "--json", "--watch"]).is_err(),
        "workspaces must reject --json combined with --watch"
    );

    assert_eq!(
        parse(&[
            "workspace",
            "create",
            "--target",
            "fleet.json",
            "--name",
            "Engineering",
        ])
        .unwrap(),
        CentralCommand::Workspace(WorkspaceCommand::Create(WorkspaceCreateArguments {
            fleet: fleet(),
            name: WorkspaceCreateName::try_from("Engineering".to_owned()).unwrap(),
            description: WorkspaceCreateDescription::try_from(String::new()).unwrap(),
            json: false,
        }))
    );

    assert_eq!(
        parse(&[
            "workspace",
            "create",
            "--target",
            "fleet.json",
            "--name",
            "Engineering",
            "--description",
            "Core engineering workspace",
            "--json",
        ])
        .unwrap(),
        CentralCommand::Workspace(WorkspaceCommand::Create(WorkspaceCreateArguments {
            fleet: fleet(),
            name: WorkspaceCreateName::try_from("Engineering".to_owned()).unwrap(),
            description: WorkspaceCreateDescription::try_from(
                "Core engineering workspace".to_owned()
            )
            .unwrap(),
            json: true,
        }))
    );

    let oversized_description = "a".repeat(2049);
    for invalid in [
        &["workspace", "create", "--target", "fleet.json"][..],
        &[
            "workspace",
            "create",
            "--target",
            "fleet.json",
            "--name",
            "",
        ][..],
        &[
            "workspace",
            "create",
            "--target",
            "fleet.json",
            "--name",
            " untrimmed ",
        ][..],
        &[
            "workspace",
            "create",
            "--target",
            "fleet.json",
            "--name",
            "Engineering",
            "--description",
            oversized_description.as_str(),
        ][..],
    ] {
        assert!(
            parse(invalid).is_err(),
            "accepted invalid workspace create arguments {invalid:?}"
        );
    }
}

#[test]
fn central_commands_allow_omitting_target_and_accept_router_root() {
    assert_eq!(
        parse(&["login", "--router-root", "/tmp/router-root"]).unwrap(),
        CentralCommand::Login(LoginArguments {
            fleet: FleetTargetArguments {
                target: None,
                router_root: Some(PathBuf::from("/tmp/router-root")),
            },
            no_browser: false,
        })
    );
    assert_eq!(
        parse(&["login", "--target", "fleet.json", "--no-browser"]).unwrap(),
        CentralCommand::Login(LoginArguments {
            fleet: FleetTargetArguments {
                target: Some(PathBuf::from("fleet.json")),
                router_root: None,
            },
            no_browser: true,
        })
    );
    assert_eq!(
        parse(&["login", "--no-browser"]).unwrap(),
        CentralCommand::Login(LoginArguments {
            fleet: FleetTargetArguments {
                target: None,
                router_root: None,
            },
            no_browser: true,
        })
    );
    assert_eq!(
        parse(&["workspaces"]).unwrap(),
        CentralCommand::Workspaces(WorkspacesListArguments {
            fleet: FleetTargetArguments {
                target: None,
                router_root: None,
            },
            json: false,
            watch: false,
        })
    );
    assert_eq!(
        parse(&[
            "workspace",
            "create",
            "--router-root",
            "/tmp/router-root",
            "--name",
            "Engineering",
        ])
        .unwrap(),
        CentralCommand::Workspace(WorkspaceCommand::Create(WorkspaceCreateArguments {
            fleet: FleetTargetArguments {
                target: None,
                router_root: Some(PathBuf::from("/tmp/router-root")),
            },
            name: WorkspaceCreateName::try_from("Engineering".to_owned()).unwrap(),
            description: WorkspaceCreateDescription::try_from(String::new()).unwrap(),
            json: false,
        }))
    );
    assert_eq!(
        parse(&["approvals", "list", "--router-root", "/tmp/router-root"]).unwrap(),
        CentralCommand::Approvals(ApprovalCommand::List {
            output: ApprovalOutput {
                fleet: FleetTargetArguments {
                    target: None,
                    router_root: Some(PathBuf::from("/tmp/router-root")),
                },
                json: false,
            },
            filter: ApprovalListFilter::Waiting,
            session_id: None,
        })
    );
}

#[test]
fn fleet_target_resolution_prefers_explicit_then_central_target_then_prod_fallback() {
    let root = tempfile::tempdir().expect("temp router root");
    let explicit = root.path().join("explicit-target.json");
    let preferred = root.path().join(DEFAULT_CENTRAL_TARGET_FILE);
    let fallback = root.path().join(FALLBACK_CENTRAL_TARGET_FILE);

    // 1. Missing default target returns actionable error naming --target <FILE> and central-target.json.
    let missing_error = FleetTargetArguments {
        target: None,
        router_root: Some(root.path().to_path_buf()),
    }
    .resolve_target()
    .expect_err("missing target should fail");
    let missing_text = missing_error.to_string();
    assert!(missing_text.contains("--target <FILE>"), "{missing_text}");
    assert!(
        missing_text.contains(&preferred.display().to_string()),
        "{missing_text}"
    );

    // 2. Fallback to prod-central-target.json when only it exists.
    std::fs::write(&fallback, "{}").expect("write prod fallback target");
    assert_eq!(
        FleetTargetArguments {
            target: None,
            router_root: Some(root.path().to_path_buf()),
        }
        .resolve_target()
        .expect("fallback target resolves"),
        fallback
    );

    // 3. Prefer central-target.json over prod-central-target.json when both exist.
    std::fs::write(&preferred, "{}").expect("write preferred target");
    assert_eq!(
        FleetTargetArguments {
            target: None,
            router_root: Some(root.path().to_path_buf()),
        }
        .resolve_target()
        .expect("preferred target resolves"),
        preferred
    );

    // 4. Explicit --target wins over saved defaults in router root.
    assert_eq!(
        FleetTargetArguments {
            target: Some(explicit.clone()),
            router_root: Some(root.path().to_path_buf()),
        }
        .resolve_target()
        .expect("explicit target resolves"),
        explicit
    );
}
