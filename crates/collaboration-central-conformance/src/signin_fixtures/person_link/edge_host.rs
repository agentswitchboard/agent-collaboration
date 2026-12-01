//! What a Central host supplies to the person-link edge oracles: its private
//! sign-in entry, its public person link, its owning store, its one injected
//! clock and its central-turn pause seam.

use crate::ConformanceResult as Result;
use serde_json::Value;
use std::time::Duration;

/// Counts of the business, proof, decision, floor and used-bearer rows a
/// refusal must leave alone.
pub(super) const OWNING_ROW_COUNTS: &str = "SELECT json_array(\
    (SELECT COUNT(*) FROM directory_workspaces),\
    (SELECT COUNT(*) FROM signin_change_records),\
    (SELECT COUNT(*) FROM admin_used_requests),\
    (SELECT COUNT(*) FROM runtime_request_log),\
    (SELECT COUNT(*) FROM signin_authorization_floors),\
    (SELECT COUNT(*) FROM signin_person_authorization_floors),\
    (SELECT COUNT(*) FROM login_used_client_link_jtis))";

#[expect(
    async_fn_in_trait,
    reason = "Test hosts are driven on their owning current-thread runtime."
)]
pub trait PersonLinkEdgeHost {
    type Hold: HeldCentralTurn;

    /// The organization the host's owning store serves.
    fn organization(&self) -> &str;
    /// The public `/ws/web` URL of `organization`; its `/ws/cli` and `/link`
    /// share the prefix.
    fn person_url(&self, organization: &str) -> String;
    /// A client for the public person link.
    fn public_client(&self) -> &reqwest::Client;
    /// Stamps the host organization with the fixture statement at the scenario's start.
    async fn stamp_organization(&self) -> Result<()>;
    /// One POST to the private sign-in entry; returns its status and body bytes.
    async fn post(&self, path: &str, body: &Value) -> Result<(u16, Vec<u8>)>;
    /// Every query projects each SQLite row as one JSON array in one text column.
    async fn rows(&self, sql: &'static str) -> Result<Vec<Value>>;
    /// Runs one statement that must change exactly one row.
    async fn execute(&self, sql: &'static str, args: &[&str]) -> Result<()> {
        self.execute_changing(sql, args, 1).await
    }
    /// Runs one statement that must change exactly `rows` rows.
    async fn execute_changing(&self, sql: &'static str, args: &[&str], rows: u64) -> Result<()>;
    /// Advances the host's one injected clock and carries it to the owning runtime.
    async fn advance(&self, elapsed: Duration) -> Result<()>;
    /// Arms the hold a workspace create reaches after it samples its applying time,
    /// inside its organization turn.
    async fn hold_after_sign_in_sample(&self) -> Result<Self::Hold>;
    /// Resolves once `count` writers wait for the organization turn.
    async fn until_central_waiting(&self, count: usize) -> Result<()>;
}

#[expect(
    async_fn_in_trait,
    reason = "Test hosts are driven on their owning current-thread runtime."
)]
pub trait HeldCentralTurn {
    /// Resolves once a request is held at the armed point.
    async fn until_held(&mut self) -> Result<()>;
    /// Lets the held request continue.
    async fn release(self) -> Result<()>;
}

/// The host's [`OWNING_ROW_COUNTS`].
pub(super) async fn owning_rows(host: &impl PersonLinkEdgeHost) -> Result<Vec<Value>> {
    host.rows(OWNING_ROW_COUNTS).await
}

/// Installs the owner's organization (revision 3) and person (revision 4) floors.
pub(super) async fn install_owner_floors(host: &impl PersonLinkEdgeHost) -> Result<()> {
    super::install_floors(host.organization(), &async |path, body, _| {
        host.post(path, body).await
    })
    .await
}
