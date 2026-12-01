//! A person lists the organization's machines and sets one machine's
//! allowance for one workspace over the real person socket.
//!
//! Every case runs on both hosts through [`PersonLinkEdgeHost`]: machines enroll
//! through the private sign-in entry, and each answer is compared with the
//! exact wire JSON the Switchboard UI decodes.

use super::super::{NOW_SECONDS, OWNER, Person, fresh_request_id};
use super::create_workspace::{create, expect_created};
use super::edge_host::{PersonLinkEdgeHost, install_owner_floors};
use super::machine_revocation::revoke;
use super::organization_reads::{answered, call_reply, expect_call};
use super::{dial, person_link_bearer};
use crate::ConformanceResult as Result;
use central_link_protocol::person_link_rpc::RevokeOrganizationMachineEnrollmentResult;
use reqwest_websocket::WebSocket;
use serde_json::{Value, json};

const LIST_CALL: &str = "listOrganizationMachines";
const SET_CALL: &str = "setMachineWorkspaceAllowance";
const RECORDS_CALL: &str = "readOrganizationChangeRecords";
const WORKSPACE_NAME: &str = "Machine management workspace";
const FIRST_MACHINE: &str = "019f0000-0000-7000-8000-00000000fa01";
const SECOND_MACHINE: &str = "019f0000-0000-7000-8000-00000000fa02";
const THIRD_MACHINE: &str = "019f0000-0000-7000-8000-00000000fa03";
const UNKNOWN_MACHINE: &str = "019f0000-0000-7000-8000-00000000fa0f";
const UNKNOWN_WORKSPACE: &str = "019f0000-0000-7000-8000-00000000fa1f";
const ALLOW: &str = "workspaceAdmin:allowMachine";
const WITHDRAW: &str = "workspaceAdmin:withdrawMachine";
const NOW_MILLIS: i64 = NOW_SECONDS * 1000;

/// The allowance changes a person made, oldest operation first.
const PERSON_ALLOWANCE_CHANGES: &str = "SELECT json_array(request_id,target_id,workspace_id,allowance_state,actor_person_id,permission_checked) FROM signin_change_records WHERE kind='machineAllowanceChanged' AND permission_checked IN ('workspaceAdmin:allowMachine','workspaceAdmin:withdrawMachine') ORDER BY request_id";
/// Every stored pair, which machine admission reads.
const STORED_PAIRS: &str = "SELECT json_array(machine_id,workspace_id,state) FROM login_machine_allowances ORDER BY machine_id,workspace_id";

#[derive(Clone, Copy, Debug)]
pub enum MachineManagementCase {
    /// Pages of two over three machines, then each state filter and the
    /// request's defaults.
    ListsPagesAndFilters,
    /// A person without `organization:view` cannot list machines.
    ListRefusedWithoutView,
    /// Allow, replay, a conflicting reuse, withdraw and allow again.
    AllowWithdrawReallow,
    RefusedWithoutPermission,
    RefusedWithoutSecondFactor,
    RefusedForRevokedMachine,
    RefusedForUnknownMachine,
    RefusedForUnknownWorkspace,
}

pub async fn check_machine_management(
    host: &impl PersonLinkEdgeHost,
    case: MachineManagementCase,
) -> Result<()> {
    host.stamp_organization().await?;
    install_owner_floors(host).await?;
    let organization = host.organization();
    let mut socket = open(host, &manager(organization)?).await?;
    let workspace = fresh_request_id(NOW_SECONDS)?;
    expect_created(
        &create(&mut socket, organization, &workspace, WORKSPACE_NAME, 1).await?,
        &workspace,
        WORKSPACE_NAME,
    )?;
    match case {
        MachineManagementCase::ListsPagesAndFilters => {
            check_list_pages(host, &mut socket, &workspace).await
        }
        MachineManagementCase::ListRefusedWithoutView => {
            enroll(host, FIRST_MACHINE, &[]).await?;
            let mut viewer = manager(organization)?;
            viewer
                .permissions
                .retain(|permission| permission != "organization:view");
            let mut refused = open(host, &viewer).await?;
            expect_call(
                &mut refused,
                1,
                organization,
                LIST_CALL,
                json!({"operationId":fresh_request_id(NOW_SECONDS)?}),
                json!({"kind":"refused","reason":{"kind":"wrongTarget"}}),
            )
            .await
        }
        MachineManagementCase::AllowWithdrawReallow => {
            check_allow_withdraw_reallow(host, &mut socket, &workspace).await
        }
        MachineManagementCase::RefusedWithoutPermission
        | MachineManagementCase::RefusedWithoutSecondFactor
        | MachineManagementCase::RefusedForRevokedMachine
        | MachineManagementCase::RefusedForUnknownMachine
        | MachineManagementCase::RefusedForUnknownWorkspace => {
            check_refusal(host, &mut socket, &workspace, case).await
        }
    }
}

async fn check_list_pages(
    host: &impl PersonLinkEdgeHost,
    socket: &mut WebSocket,
    workspace: &str,
) -> Result<()> {
    let organization = host.organization();
    let first = enroll(host, FIRST_MACHINE, &[workspace]).await?;
    let second = enroll(host, SECOND_MACHINE, &[]).await?;
    let third = enroll(host, THIRD_MACHINE, &[]).await?;
    let revoked = revoke(
        socket,
        organization,
        &fresh_request_id(NOW_SECONDS)?,
        &third,
        2,
    )
    .await?;
    if revoked != (RevokeOrganizationMachineEnrollmentResult::Revoked {}) {
        return Err(format!("the third machine was not revoked: {revoked:?}").into());
    }
    let first_view = machine_view(
        FIRST_MACHINE,
        &first,
        1,
        "active",
        vec![allowance(workspace, "active")],
    );
    let second_view = machine_view(SECOND_MACHINE, &second, 1, "active", vec![]);
    // A revocation bumps the generation and withdraws every allowance; the
    // enrollment that last enrolled stays named.
    let third_view = machine_view(THIRD_MACHINE, &third, 2, "revoked", vec![]);
    let operation = fresh_request_id(NOW_SECONDS)?;
    for (serial, request, page) in [
        (
            3,
            json!({"operationId":operation,"after":null,"limit":2,"stateFilter":"all"}),
            json!({"machines":[first_view, second_view],"next":SECOND_MACHINE}),
        ),
        (
            4,
            json!({"operationId":operation,"after":SECOND_MACHINE,"limit":2,"stateFilter":"all"}),
            json!({"machines":[third_view],"next":null}),
        ),
        (
            5,
            json!({"operationId":operation,"stateFilter":"active"}),
            json!({"machines":[first_view, second_view],"next":null}),
        ),
        (
            6,
            json!({"operationId":operation,"stateFilter":"revoked"}),
            json!({"machines":[third_view],"next":null}),
        ),
        (
            7,
            json!({"operationId":operation}),
            json!({"machines":[first_view, second_view, third_view],"next":null}),
        ),
    ] {
        expect_call(
            socket,
            serial,
            organization,
            LIST_CALL,
            request,
            answered(organization, LIST_CALL, page),
        )
        .await?;
    }
    Ok(())
}

async fn check_allow_withdraw_reallow(
    host: &impl PersonLinkEdgeHost,
    socket: &mut WebSocket,
    workspace: &str,
) -> Result<()> {
    let organization = host.organization();
    let enrollment = enroll(host, FIRST_MACHINE, &[]).await?;
    let [allow, withdraw, reallow] = [
        fresh_request_id(NOW_SECONDS)?,
        fresh_request_id(NOW_SECONDS)?,
        fresh_request_id(NOW_SECONDS)?,
    ];
    let pair = Pair {
        organization,
        workspace,
        enrollment: &enrollment,
    };
    pair.set(socket, 2, &allow, "active", applied(workspace, "active"))
        .await?;
    pair.expect_admission(host, socket, 3, "active").await?;
    // The same operation answers its first result and writes nothing more.
    pair.set(socket, 4, &allow, "active", applied(workspace, "active"))
        .await?;
    // The same operation id for another change is refused.
    pair.set(socket, 5, &allow, "withdrawn", refused("conflict"))
        .await?;
    expect_rows(
        host,
        PERSON_ALLOWANCE_CHANGES,
        vec![change(&allow, workspace, "active", ALLOW)],
        "one allowance change after a replay and a conflict",
    )
    .await?;
    pair.expect_admission(host, socket, 6, "active").await?;
    pair.set(
        socket,
        7,
        &withdraw,
        "withdrawn",
        applied(workspace, "withdrawn"),
    )
    .await?;
    pair.expect_admission(host, socket, 8, "withdrawn").await?;
    pair.set(socket, 9, &reallow, "active", applied(workspace, "active"))
        .await?;
    pair.expect_admission(host, socket, 10, "active").await?;
    expect_rows(
        host,
        PERSON_ALLOWANCE_CHANGES,
        vec![
            change(&allow, workspace, "active", ALLOW),
            change(&withdraw, workspace, "withdrawn", WITHDRAW),
            change(&reallow, workspace, "active", ALLOW),
        ],
        "one allowance change per applied operation",
    )
    .await?;
    expect_person_audit(socket, organization, workspace).await
}

/// The first machine's pair for the scenario's workspace.
struct Pair<'scenario> {
    organization: &'scenario str,
    workspace: &'scenario str,
    enrollment: &'scenario str,
}

impl Pair<'_> {
    async fn set(
        &self,
        socket: &mut WebSocket,
        serial: u16,
        operation: &str,
        state: &str,
        expected: Value,
    ) -> Result<()> {
        expect_call(
            socket,
            serial,
            self.organization,
            SET_CALL,
            json!({"operationId":operation,"machineId":FIRST_MACHINE,
                "workspaceId":self.workspace,"state":state}),
            answered(self.organization, SET_CALL, expected),
        )
        .await
    }

    /// The stored pair, which machine admission reads, holds `state`, and the
    /// list names the workspace exactly while it is active.
    async fn expect_admission(
        &self,
        host: &impl PersonLinkEdgeHost,
        socket: &mut WebSocket,
        serial: u16,
        state: &str,
    ) -> Result<()> {
        expect_rows(
            host,
            STORED_PAIRS,
            vec![json!([FIRST_MACHINE, self.workspace, state])],
            "the stored pair after the change",
        )
        .await?;
        let allowed = if state == "active" {
            vec![allowance(self.workspace, "active")]
        } else {
            vec![]
        };
        expect_list(
            socket,
            self.organization,
            serial,
            json!([machine_view(
                FIRST_MACHINE,
                self.enrollment,
                1,
                "active",
                allowed
            )]),
        )
        .await
    }
}

/// Each change is one `machineAllowanceChanged` audit record whose origin
/// names the acting person and the permission checked.
async fn expect_person_audit(
    socket: &mut WebSocket,
    organization: &str,
    workspace: &str,
) -> Result<()> {
    let page = call_reply(socket, 21, organization, RECORDS_CALL, json!({"limit":100})).await?;
    let mut changes: Vec<Value> = page
        .get("records")
        .and_then(Value::as_array)
        .ok_or("expected the audit records")?
        .iter()
        .filter(|record| {
            record.get("kind") == Some(&json!("machineAllowanceChanged"))
                && record.pointer("/origin/kind") == Some(&json!("person"))
        })
        .map(|record| {
            json!([
                record.get("machineId"),
                record.get("workspaceId"),
                record.get("state"),
                record.get("origin"),
            ])
        })
        .collect();
    changes.sort_by_key(Value::to_string);
    let origin =
        |permission: &str| json!({"kind":"person","personId":OWNER,"permissionChecked":permission});
    let mut expected = vec![
        json!([FIRST_MACHINE, workspace, "active", origin(ALLOW)]),
        json!([FIRST_MACHINE, workspace, "withdrawn", origin(WITHDRAW)]),
        json!([FIRST_MACHINE, workspace, "active", origin(ALLOW)]),
    ];
    expected.sort_by_key(Value::to_string);
    if changes != expected {
        return Err(format!("unexpected person allowance audit records: {changes:?}").into());
    }
    Ok(())
}

async fn check_refusal(
    host: &impl PersonLinkEdgeHost,
    socket: &mut WebSocket,
    workspace: &str,
    case: MachineManagementCase,
) -> Result<()> {
    let organization = host.organization();
    let enrollment = enroll(host, FIRST_MACHINE, &[]).await?;
    let mut actor = manager(organization)?;
    let (machine, target, reason) = match case {
        MachineManagementCase::RefusedWithoutPermission => {
            actor.permissions.retain(|permission| permission != ALLOW);
            (FIRST_MACHINE, workspace, json!({"kind":"notPermitted"}))
        }
        MachineManagementCase::RefusedWithoutSecondFactor => {
            actor.second_factor_at = None;
            (
                FIRST_MACHINE,
                workspace,
                json!({"kind":"secondFactorRequired","withinSeconds":900}),
            )
        }
        MachineManagementCase::RefusedForRevokedMachine => {
            let revoked = revoke(
                socket,
                organization,
                &fresh_request_id(NOW_SECONDS)?,
                &enrollment,
                2,
            )
            .await?;
            if revoked != (RevokeOrganizationMachineEnrollmentResult::Revoked {}) {
                return Err(format!("the machine was not revoked: {revoked:?}").into());
            }
            (FIRST_MACHINE, workspace, json!({"kind":"machineRevoked"}))
        }
        MachineManagementCase::RefusedForUnknownMachine => (
            UNKNOWN_MACHINE,
            workspace,
            json!({"kind":"machineNotFound"}),
        ),
        MachineManagementCase::RefusedForUnknownWorkspace => (
            FIRST_MACHINE,
            UNKNOWN_WORKSPACE,
            json!({"kind":"workspaceNotFound"}),
        ),
        MachineManagementCase::ListsPagesAndFilters
        | MachineManagementCase::ListRefusedWithoutView
        | MachineManagementCase::AllowWithdrawReallow => {
            return Err(format!("{case:?} is not a refusal case").into());
        }
    };
    let mut caller = open(host, &actor).await?;
    expect_call(
        &mut caller,
        1,
        organization,
        SET_CALL,
        json!({"operationId":fresh_request_id(NOW_SECONDS)?,"machineId":machine,
            "workspaceId":target,"state":"active"}),
        answered(
            organization,
            SET_CALL,
            json!({"result":"refused","reason":reason}),
        ),
    )
    .await?;
    expect_rows(host, PERSON_ALLOWANCE_CHANGES, vec![], "a refused change").await?;
    expect_rows(host, STORED_PAIRS, vec![], "a refused change").await
}

/// The owner, allowed to manage machines and revoke them.
fn manager(organization: &str) -> Result<Person> {
    let mut person = Person::owner(organization, NOW_SECONDS)?;
    person
        .permissions
        .extend([ALLOW, WITHDRAW, "machine:revoke"].map(str::to_owned));
    Ok(person)
}

async fn open(host: &impl PersonLinkEdgeHost, person: &Person) -> Result<WebSocket> {
    dial(
        host.public_client(),
        &host.person_url(host.organization()),
        &person_link_bearer(person, NOW_SECONDS, 100, 140)?,
    )
    .await
}

/// Approves and completes one enrollment through the private sign-in entry,
/// allowed into `workspaces`; returns its enrollment id.
async fn enroll(
    host: &impl PersonLinkEdgeHost,
    machine: &str,
    workspaces: &[&str],
) -> Result<String> {
    let organization = host.organization();
    let (status, body) = host
        .post(
            "/internal/device-login-decisions",
            &json!({"organizationId":organization,"approver":OWNER,
                "permissionChecked":"machine:enroll","requestId":fresh_request_id(NOW_SECONDS)?,
                "machineId":machine,"label":label(machine),"allowedWorkspaces":workspaces,
                "approverSecondFactorAt":NOW_SECONDS-60,"codeExpiresAt":NOW_SECONDS+600}),
        )
        .await?;
    let approval: Value = serde_json::from_slice(&body)?;
    let enrollment = approval
        .get("enrollmentId")
        .and_then(Value::as_str)
        .filter(|_| status == 200 && approval.get("result") == Some(&json!("approved")))
        .ok_or_else(|| format!("{machine}: enrollment was not approved: {approval}"))?
        .to_owned();
    let (status, body) = host
        .post(
            "/internal/machine-token-decisions",
            &json!({"organizationId":organization,"enrollmentId":enrollment,"clientId":enrollment}),
        )
        .await?;
    let grant: Value = serde_json::from_slice(&body)?;
    if status != 200
        || grant.get("result") != Some(&json!("grant"))
        || grant.get("machineId") != Some(&json!(machine))
    {
        return Err(format!("{machine}: the enrollment did not complete: {grant}").into());
    }
    Ok(enrollment)
}

fn label(machine: &str) -> String {
    let suffix: String = machine.chars().skip(machine.chars().count().saturating_sub(2)).collect();
    format!("Managed machine {suffix}")
}

fn machine_view(
    machine: &str,
    enrollment: &str,
    generation: u64,
    state: &str,
    allowed: Vec<Value>,
) -> Value {
    json!({
        "machineId":machine,"enrollmentId":enrollment,"enrollmentGeneration":generation,
        "label":label(machine),"state":state,"presence":{"kind":"unknown"},
        "allowedWorkspaces":allowed,"createdAtMillis":NOW_MILLIS,"updatedAtMillis":NOW_MILLIS,
    })
}

fn allowance(workspace: &str, state: &str) -> Value {
    json!({"workspaceId":workspace,"workspaceName":WORKSPACE_NAME,"state":state,
        "updatedAtMillis":NOW_MILLIS})
}

fn applied(workspace: &str, state: &str) -> Value {
    json!({"result":"applied","allowance":allowance(workspace, state)})
}

fn refused(kind: &str) -> Value {
    json!({"result":"refused","reason":{"kind":kind}})
}

fn change(operation: &str, workspace: &str, state: &str, permission: &str) -> Value {
    json!([
        format!("personLink:{operation}:machineAllowanceChanged:{workspace}"),
        FIRST_MACHINE,
        workspace,
        state,
        OWNER,
        permission,
    ])
}

async fn expect_list(
    socket: &mut WebSocket,
    organization: &str,
    serial: u16,
    machines: Value,
) -> Result<()> {
    expect_call(
        socket,
        serial,
        organization,
        LIST_CALL,
        json!({"operationId":fresh_request_id(NOW_SECONDS)?}),
        answered(
            organization,
            LIST_CALL,
            json!({"machines":machines,"next":null}),
        ),
    )
    .await
}

async fn expect_rows(
    host: &impl PersonLinkEdgeHost,
    sql: &'static str,
    expected: Vec<Value>,
    label: &str,
) -> Result<()> {
    let rows = host.rows(sql).await?;
    if rows != expected {
        return Err(format!("{label}: stored {rows:?}, expected {expected:?}").into());
    }
    Ok(())
}
