use super::{PolicyInputs, PolicySubject, PolicyVerdict, evaluate_tool_call};
use crate::mcp_control_plane::catalog_rows::{AccountRow, ConnectorRow};
use crate::mcp_control_plane::workspace_policy_rows::AttachmentRow;
use central_engine_test_support::reach::ReachTracker;
use central_link_protocol::mcp_control_plane_rpc::{
    AccountOwnership, AccountView, AttachmentBinding, AttachmentView, ConnectorDefaults,
    ConnectorScope, ConnectorView, SubjectGrantView, ToolRuleSetting, ToolRuleView,
};
use workspace_model::mcp_control_plane::{
    AccountAccessState, AccountCredentialState, AttachmentLoadingMode, AttachmentState,
    AttachmentSubjectPolicy, ConnectorAuthMode, ConnectorState, GrantCeilingMode, GrantState,
    GrantSubjectKind, McpBackendKind, McpToolDescriptor, McpToolDescriptors, McpToolName,
    ToolRuleMode,
};
use workspace_rules::mcp_account_access_machine::McpAccountAccessStatus;

const ALICE: &str = "019f0000-0000-7000-8000-0000000a11ce";
const QUINN: &str = "019f0000-0000-7000-8000-00000000b0b0";
const MACHINE: &str = "019f0000-0000-7000-8000-00000000aac0";
const BOT: &str = "019f0000-0000-7000-8000-00000000b077";
const ACCOUNT: &str = "019f0000-0000-7000-8000-0000000acc01";
const AT: &str = "2026-12-10T10:00:00.000Z";

fn tool(name: &str) -> McpToolName {
    McpToolName::try_from(name).unwrap()
}

fn connector(revision: u32, scopes: &[&str]) -> ConnectorRow {
    ConnectorRow {
        view: ConnectorView {
            connector_id: "019f0000-0000-7000-8000-00000000c0c0".parse().unwrap(),
            scope: ConnectorScope::Org {},
            display_name: "Linear".into(),
            endpoint_url: "https://mcp.linear.example/mcp".try_into().unwrap(),
            backend_kind: McpBackendKind::RemoteMcp,
            auth_mode: ConnectorAuthMode::Oauth2McpDcr,
            defaults: ConnectorDefaults {
                default_mode: ToolRuleMode::Ask,
                per_tool: [(tool("list_issues"), ToolRuleMode::Allow)].into(),
            },
            org_hard_ceiling: None,
            tools: McpToolDescriptors::try_from(vec![
                McpToolDescriptor {
                    tool_name: tool("create_issue"),
                    schema_revision: revision,
                    input_schema: serde_json::json!({}),
                    required_scopes: scopes
                        .iter()
                        .map(|scope| (*scope).try_into().unwrap())
                        .collect(),
                },
                McpToolDescriptor {
                    tool_name: tool("list_issues"),
                    schema_revision: 1,
                    input_schema: serde_json::json!({}),
                    required_scopes: Vec::new(),
                },
            ])
            .unwrap(),
            tool_schema_revision: 3,
            catalog_revision: 7,
            state: ConnectorState::Registered,
        },
        registered_by: QUINN.parse().unwrap(),
        created_at: AT.parse().unwrap(),
    }
}

fn account(owner: Option<&str>, credential: AccountCredentialState) -> AccountRow {
    AccountRow {
        view: AccountView {
            account_id: ACCOUNT.parse().unwrap(),
            connector_id: "019f0000-0000-7000-8000-00000000c0c0".parse().unwrap(),
            ownership: owner.map_or(AccountOwnership::OrgShared {}, |owner| {
                AccountOwnership::PersonalOwnerOnly {
                    owner_person_id: owner.parse().unwrap(),
                }
            }),
            provider_subject: Some("sub".into()),
            granted_scopes: vec!["issues:write".try_into().unwrap()],
            pinned_hosts: vec!["api.linear.app".try_into().unwrap()],
            access_state: AccountAccessState::Connected,
            credential_state: credential,
            account_generation: 4,
        },
        access: McpAccountAccessStatus::Connected {
            generation: 4,
            pending_ceremony: None,
            last_activated: None,
        },
    }
}

fn attachment(binding: AttachmentBinding, policy: AttachmentSubjectPolicy) -> AttachmentRow {
    AttachmentRow {
        view: AttachmentView {
            attachment_id: "019f0000-0000-7000-8000-00000000a77a".parse().unwrap(),
            workspace_id: "019f0000-0000-7000-8000-00000000000a".parse().unwrap(),
            connector_id: "019f0000-0000-7000-8000-00000000c0c0".parse().unwrap(),
            binding,
            workspace_manager_ceiling: ToolRuleMode::Allow,
            subject_policy: policy,
            alias: "linear".try_into().unwrap(),
            loading_mode: AttachmentLoadingMode::Direct,
            state: AttachmentState::Enabled,
            attachment_revision: 2,
            workspace_policy_revision: 5,
        },
        attached_by: QUINN.parse().unwrap(),
        created_at: AT.parse().unwrap(),
    }
}

fn org_binding() -> AttachmentBinding {
    AttachmentBinding::OrgShared {
        account_id: ACCOUNT.parse().unwrap(),
    }
}

fn rule(setting: ToolRuleSetting, reviewed: i64) -> ToolRuleView {
    ToolRuleView {
        tool_name: tool("create_issue"),
        setting,
        reviewed_tool_schema_revision: reviewed,
    }
}

fn grant(kind: GrantSubjectKind, id: &str, ceiling: GrantCeilingMode) -> SubjectGrantView {
    SubjectGrantView {
        grant_id: "019f0000-0000-7000-8000-000000006a01".parse().unwrap(),
        attachment_id: "019f0000-0000-7000-8000-00000000a77a".parse().unwrap(),
        subject_kind: kind,
        subject_id: id.into(),
        ceiling,
        state: GrantState::Active,
    }
}

struct Case {
    subject: PolicySubject,
    attachment: AttachmentRow,
    grants: Vec<SubjectGrantView>,
    connector: ConnectorRow,
    account: Option<AccountRow>,
    rule: Option<ToolRuleView>,
    owner_active: bool,
}

impl Case {
    fn org() -> Self {
        Self {
            subject: PolicySubject::Person(QUINN.parse().unwrap()),
            attachment: attachment(
                org_binding(),
                AttachmentSubjectPolicy::AllMembersAndMachines,
            ),
            grants: Vec::new(),
            connector: connector(1, &["issues:write"]),
            account: Some(account(None, AccountCredentialState::Active)),
            rule: Some(rule(ToolRuleSetting::Inherit {}, 1)),
            owner_active: true,
        }
    }

    fn inputs<'a>(&'a self, name: &'a McpToolName) -> PolicyInputs<'a> {
        PolicyInputs {
            subject: &self.subject,
            attachment: &self.attachment,
            grants: &self.grants,
            connector: &self.connector,
            account: self.account.as_ref(),
            rule: self.rule.as_ref(),
            tool: name,
            personal_owner_active: self.owner_active,
        }
    }

    fn effective(&self, grant: Option<ToolRuleMode>) -> ToolRuleMode {
        super::effective_mode(
            &self.inputs(&tool("create_issue")),
            self.rule.as_ref().unwrap(),
            grant,
        )
    }

    fn verdict(&self) -> PolicyVerdict {
        evaluate_tool_call(
            &self.inputs(&tool("create_issue")),
            1,
            matches!(self.subject, PolicySubject::Machine(_)).then_some(1),
        )
    }
}

fn is_ask(verdict: &PolicyVerdict) -> bool {
    matches!(verdict, PolicyVerdict::Ask { .. })
}

#[test]
fn an_org_call_inherits_the_connector_default_under_every_ceiling() {
    let mut case = Case::org();
    let PolicyVerdict::Ask {
        revisions,
        required_approver,
    } = case.verdict()
    else {
        panic!("{:?}", case.verdict());
    };
    assert_eq!(required_approver, None);
    assert_eq!(
        (
            revisions.workspace_policy_revision,
            revisions.catalog_revision,
            revisions.tool_schema_revision,
            revisions.attachment_revision,
            revisions.account_generation
        ),
        (5, 7, 1, 2, 4)
    );
    case.rule = Some(rule(
        ToolRuleSetting::Explicit {
            mode: ToolRuleMode::Allow,
        },
        1,
    ));
    assert!(matches!(case.verdict(), PolicyVerdict::Allow { .. }));
    case.attachment.view.workspace_manager_ceiling = ToolRuleMode::Ask;
    assert!(is_ask(&case.verdict()));
    case.connector.view.org_hard_ceiling = Some(ToolRuleMode::Deny);
    assert_eq!(case.verdict(), PolicyVerdict::Denied);
}

/// R3 / V2 case 4: an upstream schema change (S1 -> S2) or a new tool fails
/// closed until this workspace reviews it; a workspace that reviewed S2 runs.
#[test]
fn an_unreviewed_or_changed_tool_is_denied_without_an_approval() {
    let mut reviewed_at_s1 = Case::org();
    reviewed_at_s1.connector = connector(2, &["issues:write"]);
    assert_eq!(reviewed_at_s1.verdict(), PolicyVerdict::Denied);
    reviewed_at_s1.rule = None;
    assert_eq!(reviewed_at_s1.verdict(), PolicyVerdict::Denied);
    let mut reviewed_at_s2 = Case::org();
    reviewed_at_s2.connector = connector(2, &["issues:write"]);
    reviewed_at_s2.rule = Some(rule(ToolRuleSetting::Inherit {}, 2));
    assert!(is_ask(&reviewed_at_s2.verdict()));
}

/// R3: account health separates connect from retry and never asks.
#[test]
fn account_health_answers_unavailable_or_retryable() {
    let mut case = Case::org();
    case.account = Some(account(None, AccountCredentialState::ReauthRequired));
    assert_eq!(case.verdict(), PolicyVerdict::AccountUnavailable);
    case.account = Some(account(None, AccountCredentialState::Degraded));
    assert_eq!(case.verdict(), PolicyVerdict::RetryableUnavailable);
    case.account = Some(account(None, AccountCredentialState::Active));
    case.connector = connector(1, &["issues:admin"]);
    assert_eq!(case.verdict(), PolicyVerdict::AccountUnavailable);
    let mut disconnecting = Case::org();
    if let Some(account) = &mut disconnecting.account {
        account.view.access_state = AccountAccessState::Disconnecting;
    }
    assert_eq!(disconnecting.verdict(), PolicyVerdict::AccountUnavailable);
}

/// D15: Workspace Bots are default-deny; grants only ever narrow; a deny
/// ceiling hides the attachment from that machine.
#[test]
fn subject_grants_admit_bots_explicitly_and_only_narrow() {
    let mut bot = Case::org();
    bot.subject = PolicySubject::WorkspaceBot(BOT.parse().unwrap());
    assert_eq!(bot.verdict(), PolicyVerdict::NotPermitted);
    bot.grants = vec![grant(
        GrantSubjectKind::WorkspaceBot,
        BOT,
        GrantCeilingMode::Inherit,
    )];
    assert!(is_ask(&bot.verdict()));
    let mut machine = Case::org();
    machine.subject = PolicySubject::Machine(MACHINE.parse().unwrap());
    machine.rule = Some(rule(
        ToolRuleSetting::Explicit {
            mode: ToolRuleMode::Allow,
        },
        1,
    ));
    assert!(matches!(machine.verdict(), PolicyVerdict::Allow { .. }));
    machine.grants = vec![grant(
        GrantSubjectKind::Machine,
        MACHINE,
        GrantCeilingMode::Ask,
    )];
    assert!(is_ask(&machine.verdict()));
    machine.grants = vec![grant(
        GrantSubjectKind::Machine,
        MACHINE,
        GrantCeilingMode::Deny,
    )];
    assert_eq!(machine.verdict(), PolicyVerdict::NotPermitted);
    let mut allowlist = Case::org();
    allowlist.attachment.view.subject_policy = AttachmentSubjectPolicy::ExplicitAllowlist;
    assert_eq!(allowlist.verdict(), PolicyVerdict::NotPermitted);
}

/// D12 / F-35: a personal attachment pins its approval to its owner, needs
/// the owner's own account, and stops when the owner leaves the workspace.
#[test]
fn a_personal_attachment_pins_its_owner_and_stops_when_the_owner_leaves() {
    let mut case = Case::org();
    case.attachment = attachment(
        AttachmentBinding::PersonalOwnerOnly {
            owner_person_id: ALICE.parse().unwrap(),
            account_id: Some(ACCOUNT.parse().unwrap()),
            owner_personal_default: ToolRuleMode::Allow,
        },
        AttachmentSubjectPolicy::AllMembersAndMachines,
    );
    case.attachment.view.workspace_manager_ceiling = ToolRuleMode::Ask;
    case.account = Some(account(Some(ALICE), AccountCredentialState::Active));
    let PolicyVerdict::Ask {
        required_approver, ..
    } = case.verdict()
    else {
        panic!("{:?}", case.verdict());
    };
    assert_eq!(required_approver, Some(ALICE.parse().unwrap()));
    case.owner_active = false;
    assert_eq!(case.verdict(), PolicyVerdict::NotPermitted);
    case.owner_active = true;
    case.account = Some(account(Some(QUINN), AccountCredentialState::Active));
    assert_eq!(case.verdict(), PolicyVerdict::NotPermitted);
    if let AttachmentBinding::PersonalOwnerOnly { account_id, .. } =
        &mut case.attachment.view.binding
    {
        *account_id = None;
    }
    case.account = None;
    assert_eq!(case.verdict(), PolicyVerdict::AccountUnavailable);
}

#[test]
fn exact_effective_mode_at_every_rule_and_ceiling_combination() {
    use ToolRuleMode::{Allow, Ask, AutoDecide, Deny};
    let mut case = Case::org();
    let mut checked = 0;
    for &mode in ToolRuleMode::ALL {
        case.rule = Some(rule(ToolRuleSetting::Explicit { mode }, 1));
        for &manager in ToolRuleMode::ALL {
            case.attachment.view.workspace_manager_ceiling = manager;
            for org in std::iter::once(None).chain(ToolRuleMode::ALL.iter().copied().map(Some)) {
                case.connector.view.org_hard_ceiling = org;
                for cap in [None, Some(Ask), Some(Deny)] {
                    let values = [Some(mode), Some(manager), org, cap];
                    let expected = [Deny, Ask, AutoDecide, Allow]
                        .into_iter()
                        .find(|value| values.contains(&Some(*value)))
                        .unwrap();
                    assert_eq!(case.effective(cap), expected, "{values:?}");
                    checked += 1;
                }
            }
        }
    }
    assert_eq!(checked, 240);
}

const MONOTONIC_REACH: [&str; 5] = [
    "auto tightened to ask",
    "allow",
    "ask",
    "denied",
    "not permitted",
];

/// R2/R3 campaign: tightening any one input (rule, manager ceiling, org
/// ceiling, grant ceiling) never loosens the verdict.
#[test]
fn tightening_any_input_never_loosens_the_verdict() {
    let mut reach = ReachTracker::new(&MONOTONIC_REACH);
    hegel::Hegel::new(|case| tightening_is_monotonic(&case, &mut reach))
        .settings(hegel::Settings::new().test_cases(2000))
        .run();
    eprintln!("mcp policy monotonic reach: {reach:?}");
    reach.assert_all_reached();
}

fn strictness(verdict: &PolicyVerdict) -> u8 {
    match verdict {
        PolicyVerdict::Allow { .. } => 0,
        PolicyVerdict::Ask { .. } => 1,
        PolicyVerdict::Denied => 2,
        PolicyVerdict::NotPermitted
        | PolicyVerdict::UnknownTool
        | PolicyVerdict::AccountUnavailable
        | PolicyVerdict::RetryableUnavailable => 3,
    }
}

fn tightening_is_monotonic(case: &hegel::TestCase, reach: &mut ReachTracker) {
    use hegel::generators as gs;
    let modes = ToolRuleMode::ALL.to_vec();
    let ceilings = vec![
        GrantCeilingMode::Inherit,
        GrantCeilingMode::Ask,
        GrantCeilingMode::Deny,
    ];
    let mut base = Case::org();
    base.subject = PolicySubject::Machine(MACHINE.parse().unwrap());
    base.rule = Some(rule(
        ToolRuleSetting::Explicit {
            mode: case.draw(gs::sampled_from(modes.clone())),
        },
        1,
    ));
    base.attachment.view.workspace_manager_ceiling = case.draw(gs::sampled_from(modes.clone()));
    base.connector.view.org_hard_ceiling = case
        .draw(gs::booleans())
        .then(|| case.draw(gs::sampled_from(modes.clone())));
    base.grants = vec![grant(
        GrantSubjectKind::Machine,
        MACHINE,
        case.draw(gs::sampled_from(ceilings)),
    )];
    let before = base.verdict();
    let prior_mode = base.effective(base.grants[0].ceiling.cap());
    // Tighten one input, preserving an existing denial.
    let which = case.draw(gs::integers::<u8>().min_value(0).max_value(3));
    let tighter = |mode: ToolRuleMode| match mode {
        ToolRuleMode::Allow | ToolRuleMode::AutoDecide => ToolRuleMode::Ask,
        ToolRuleMode::Ask | ToolRuleMode::Deny => ToolRuleMode::Deny,
    };
    match which {
        0 => {
            if let Some(ToolRuleView {
                setting: ToolRuleSetting::Explicit { mode },
                ..
            }) = &mut base.rule
            {
                *mode = tighter(*mode);
            }
        }
        1 => {
            base.attachment.view.workspace_manager_ceiling =
                tighter(base.attachment.view.workspace_manager_ceiling)
        }
        2 => base.connector.view.org_hard_ceiling = Some(ToolRuleMode::Deny),
        _ => base.grants[0].ceiling = GrantCeilingMode::Deny,
    }
    let after = base.verdict();
    assert!(
        strictness(&after) >= strictness(&before),
        "{before:?} -> {after:?}"
    );
    if prior_mode == ToolRuleMode::AutoDecide && which <= 1 {
        assert_eq!(
            base.effective(base.grants[0].ceiling.cap()),
            ToolRuleMode::Ask
        );
        assert!(is_ask(&after));
        reach.mark("auto tightened to ask");
    }
    reach.mark(match before {
        PolicyVerdict::Allow { .. } => "allow",
        PolicyVerdict::Ask { .. } => "ask",
        PolicyVerdict::Denied => "denied",
        _ => "not permitted",
    });
}
