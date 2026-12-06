//! The V12 oracle's independent model of R45–R47 effects, and the SQL
//! projections of the owning stores it is compared with after every step.
use std::collections::BTreeMap;

use central_storage::{SqlValue, Statement};
use collaboration_central_conformance::ConformanceResult as Result;
use collaboration_central_tokio::TokioWorkspaceHost;
use fleet_identity_protocol::OrganizationId;
use workspace_ids::{WorkLogEntryId, WorkspaceId};

use super::super::approval_writer_crash_cut_families::ensure;

/// One expected `approval_requests` row and its bot link, if any.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct Provenance {
    pub(super) origin: String,
    pub(super) machine: Option<String>,
    pub(super) workspace: String,
    pub(super) bot: Option<String>,
    pub(super) bot_session: Option<String>,
}

/// A collaboration's lifecycle state as `workspace_collaborations` stores it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum PairState {
    Proposed,
    Active,
    Revoked,
}

impl PairState {
    const fn stored(self) -> &'static str {
        match self {
            Self::Proposed => "proposed",
            Self::Active => "active",
            Self::Revoked => "revoked",
        }
    }
}

/// What the requirements say the owners hold after the history so far.
#[derive(Default)]
pub(super) struct Model {
    pub(super) approvals: Vec<Provenance>,
    /// Peer workspace to its collaboration with the home workspace.
    pub(super) pairs: BTreeMap<&'static str, (String, PairState)>,
    pub(super) decision_recorded: bool,
}

/// Where the owners the model describes are found.
pub(super) struct Owners<'history> {
    pub(super) host: &'history TokioWorkspaceHost,
    pub(super) organization: &'history OrganizationId,
    pub(super) home: &'history WorkspaceId,
    pub(super) decision_workspace: &'history WorkspaceId,
    pub(super) entry_id: &'history WorkLogEntryId,
}

fn text(value: impl ToString) -> SqlValue {
    SqlValue::Text(value.to_string())
}

fn optional_text(value: &SqlValue) -> Result<Option<String>> {
    match value {
        SqlValue::Null => Ok(None),
        SqlValue::Text(text) => Ok(Some(text.clone())),
        other => Err(format!("expected text or NULL, got {other:?}").into()),
    }
}

impl Model {
    /// The owning stores, read through independent SQL, must equal the model.
    pub(super) async fn check(&self, owners: &Owners<'_>, stage: &str) -> Result<()> {
        let runtime = owners.host.central(owners.organization).await?;
        let central = runtime.runtime().statement_host();

        let stored = central
            .read(Statement {
                sql: "SELECT r.origin_kind, r.machine_id, r.workspace_id, b.bot_id, b.bot_session_id
                      FROM approval_requests r
                      LEFT JOIN workspace_bot_approval_requests b ON b.approval_request_id = r.approval_row_id",
                args: vec![],
            })
            .await?;
        let mut approvals = stored
            .rows
            .iter()
            .map(|row| match row.as_slice() {
                [
                    SqlValue::Text(origin),
                    machine,
                    SqlValue::Text(workspace),
                    bot,
                    bot_session,
                ] => Ok(Provenance {
                    origin: origin.clone(),
                    machine: optional_text(machine)?,
                    workspace: workspace.clone(),
                    bot: optional_text(bot)?,
                    bot_session: optional_text(bot_session)?,
                }),
                other => Err(format!("unexpected provenance row {other:?}").into()),
            })
            .collect::<Result<Vec<_>>>()?;
        approvals.sort();
        let mut expected = self.approvals.clone();
        expected.sort();
        ensure(approvals == expected, || {
            format!("{stage}: approval provenance {approvals:?}, model {expected:?}")
        })?;

        let mut pairs = central
            .read(Statement {
                sql: "SELECT workspace_a_id, workspace_b_id, state, collaboration_id FROM workspace_collaborations",
                args: vec![],
            })
            .await?
            .rows;
        pairs.sort_by_key(|row| format!("{row:?}"));
        let home = owners.home.to_string();
        let mut expected: Vec<Vec<SqlValue>> = self
            .pairs
            .iter()
            .map(|(peer, (id, state))| {
                let (first, second) = if home.as_str() < *peer {
                    (home.clone(), (*peer).to_owned())
                } else {
                    ((*peer).to_owned(), home.clone())
                };
                vec![text(first), text(second), text(state.stored()), text(id)]
            })
            .collect();
        expected.sort_by_key(|row| format!("{row:?}"));
        ensure(pairs == expected, || {
            format!("{stage}: collaborations {pairs:?}, model {expected:?}")
        })?;

        let decision = runtime
            .runtime()
            .inspect_workspace(
                owners.decision_workspace,
                Statement {
                    sql: "SELECT category, status, superseded_by_entry_id,
                             (SELECT count(*) FROM workspace_work_log_tags WHERE entry_id=?1 AND tag='decision'),
                             (SELECT count(*) FROM workspace_changes WHERE item_id=?1 AND item_kind='workLogEntry' AND change_kind='created')
                          FROM workspace_work_log_entries WHERE entry_id=?1",
                    args: vec![text(owners.entry_id)],
                },
            )
            .await?;
        let expected: Vec<Vec<SqlValue>> = if self.decision_recorded {
            vec![vec![
                text("decisionOwner"),
                text("current"),
                SqlValue::Null,
                SqlValue::Integer(1.try_into()?),
                SqlValue::Integer(1.try_into()?),
            ]]
        } else {
            vec![]
        };
        ensure(decision.rows == expected, || {
            format!("{stage}: decision {:?}, model {expected:?}", decision.rows)
        })
    }
}
