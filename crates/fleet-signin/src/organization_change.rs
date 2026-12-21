//! Sign-in change records share the stamp/effect atomic batch.
use central_storage::{GuardedStatement, ReadOutcome, SafeInteger, SqlValue, StoreFailure};
use fleet_identity_protocol::UnixMillis;
use fleet_runtime_ports::{
    guarded_statements::exact,
    stored_values::{column, string},
    workspace_decode_error::corrupt as bad_value,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use sqlx::{Database, Encode, IntoArguments, Type, query::Query};
use uuid::Uuid;
use workspace_ids::{MachineId, WorkspaceId};
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename = "TargetedOrganizationChangeKind", rename_all = "camelCase")]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum OrganizationChangeKind {
    OrganizationProvisioned,
    StampRenewed,
    WorkspaceCreated,
    MachineEnrolled,
    MachineRevoked,
    MachineExpired,
    TicketSigningKeyStaged,
    TicketSigningKeyActivated,
    TicketSigningKeyRetired,
    TicketSigningKeyRevoked,
}

impl OrganizationChangeKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OrganizationProvisioned => "organizationProvisioned",
            Self::StampRenewed => "stampRenewed",
            Self::WorkspaceCreated => "workspaceCreated",
            Self::MachineEnrolled => "machineEnrolled",
            Self::MachineRevoked => "machineRevoked",
            Self::TicketSigningKeyStaged => "ticketSigningKeyStaged",
            Self::TicketSigningKeyActivated => "ticketSigningKeyActivated",
            Self::TicketSigningKeyRetired => "ticketSigningKeyRetired",
            Self::TicketSigningKeyRevoked => "ticketSigningKeyRevoked",
            Self::MachineExpired => "machineExpired",
        }
    }
    pub fn parse(value: &str) -> Result<Self, StoreFailure> {
        match value {
            "organizationProvisioned" => Ok(Self::OrganizationProvisioned),
            "stampRenewed" => Ok(Self::StampRenewed),
            "workspaceCreated" => Ok(Self::WorkspaceCreated),
            "machineEnrolled" => Ok(Self::MachineEnrolled),
            "machineRevoked" => Ok(Self::MachineRevoked),
            "ticketSigningKeyStaged" => Ok(Self::TicketSigningKeyStaged),
            "ticketSigningKeyActivated" => Ok(Self::TicketSigningKeyActivated),
            "ticketSigningKeyRetired" => Ok(Self::TicketSigningKeyRetired),
            "ticketSigningKeyRevoked" => Ok(Self::TicketSigningKeyRevoked),
            "machineExpired" => Ok(Self::MachineExpired),
            _ => Err(corrupt("kind", "unknown change kind")),
        }
    }
}

/// A sign-in-originated change carries no person or permission; none is invented.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum OrganizationChangeOrigin {
    /// An empty struct variant so an unknown field is refused like any other.
    SignInProvisioning {},
    Automatic {},
    Person {
        person_id: String,
        permission_checked: String,
    },
}

/// The operation's own identity; a repeat of that operation finds this row.
#[derive(Clone, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct ChangeRequestId(String);

impl TryFrom<String> for ChangeRequestId {
    type Error = StoreFailure;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value.is_empty() || value.len() > 128 || value.contains('\0') {
            return Err(corrupt(
                "request_id",
                "request identity is not bounded text",
            ));
        }
        Ok(Self(value))
    }
}
impl From<ChangeRequestId> for String {
    fn from(value: ChangeRequestId) -> Self {
        value.0
    }
}
impl JsonSchema for ChangeRequestId {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "ChangeRequestId".into()
    }
    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({"type":"string","minLength":1,"maxLength":128})
    }
}

impl ChangeRequestId {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    rename = "TargetedOrganizationChangeRecord",
    rename_all = "camelCase",
    deny_unknown_fields
)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub struct OrganizationChangeRecord {
    #[schemars(with = "String", extend("format" = "uuid"))]
    pub id: Uuid,
    pub request_id: ChangeRequestId,
    pub kind: OrganizationChangeKind,
    pub origin: OrganizationChangeOrigin,
    pub target_id: String,
    pub created_at_millis: UnixMillis,
}

pub const MACHINE_ALLOWANCE_CHANGE_KIND: &str = "machineAllowanceChanged";
/// A person's allowance request that left the pair as it was. The row is the
/// operation's receipt, so a repeat answers the same result; it is not a pair
/// transition and never appears in the organization's audit pages.
pub const MACHINE_ALLOWANCE_UNCHANGED_KIND: &str = "machineAllowanceUnchanged";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum MachineAllowanceState {
    Active,
    Withdrawn,
}

impl MachineAllowanceState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Withdrawn => "withdrawn",
        }
    }

    fn from_stored(value: &str) -> Result<Self, StoreFailure> {
        match value {
            "active" => Ok(Self::Active),
            "withdrawn" => Ok(Self::Withdrawn),
            _ => Err(corrupt("allowance_state", "unknown allowance state")),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MachineAllowanceChange {
    pub id: Uuid,
    pub request_id: ChangeRequestId,
    pub origin: OrganizationChangeOrigin,
    pub machine_id: MachineId,
    pub workspace_id: WorkspaceId,
    pub state: MachineAllowanceState,
    pub created_at_millis: UnixMillis,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum StoredOrganizationChange {
    TargetedChange(OrganizationChangeRecord),
    MachineAllowanceChanged(MachineAllowanceChange),
    /// The receipt of a request that found the pair already as requested.
    MachineAllowanceUnchanged(MachineAllowanceChange),
}

/// One record of the organization's audit feed: an actual change. Receipts of
/// requests that changed nothing are kept out of it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AuditedOrganizationChange {
    TargetedChange(OrganizationChangeRecord),
    MachineAllowanceChanged(MachineAllowanceChange),
}

fn corrupt(field: &str, _message: impl std::fmt::Display) -> StoreFailure {
    bad_value(&format!("signin_change_records.{field}"))
}
fn text(value: impl ToString) -> SqlValue {
    SqlValue::Text(value.to_string())
}
fn integer(value: i64) -> Result<SqlValue, StoreFailure> {
    value
        .try_into()
        .map(SqlValue::Integer)
        .map_err(|_| bad_value("signin_change_records.created_at"))
}
fn private_id(value: &str) -> Result<Uuid, StoreFailure> {
    let id = Uuid::parse_str(value).map_err(|_| bad_value("signin_change_records.id"))?;
    if !fleet_runtime_ports::uuid_v7(id) || id.to_string() != value {
        return Err(bad_value("signin_change_records.id"));
    }
    Ok(id)
}
pub(crate) struct AuditInput<'record> {
    id: String,
    request: &'record str,
    kind: &'static str,
    origin: &'static str,
    person: Option<&'record str>,
    permission: Option<&'record str>,
    target: &'record str,
    timestamp: SafeInteger,
    allowance: Option<AuditAllowanceFields<'record>>,
}

#[derive(Clone, Copy)]
struct AuditAllowanceFields<'record> {
    workspace: &'record str,
    state: &'static str,
}

impl OrganizationChangeRecord {
    fn validate_renewal_digest(&self) -> Result<(), StoreFailure> {
        // Only a sign-in renewal identifies the request by the new compact's digest.
        if self.kind == OrganizationChangeKind::StampRenewed
            && matches!(self.origin, OrganizationChangeOrigin::SignInProvisioning {})
        {
            fleet_contracts::OrganizationStatementDigest::try_from(
                self.request_id.as_str().to_owned(),
            )
            .map_err(|_| bad_value("signin_change_records.request_id"))?;
        }
        Ok(())
    }

    pub(crate) fn insert_values(&self) -> Result<AuditInput<'_>, StoreFailure> {
        self.validate_renewal_digest()?;
        let id = self.id.to_string();
        private_id(&id)?;
        let (origin, person, permission) = origin_values(&self.origin)?;
        if self.target_id.is_empty() {
            return Err(bad_value("signin_change_records.target_id"));
        }
        Ok(AuditInput {
            id,
            request: self.request_id.as_str(),
            kind: self.kind.as_str(),
            origin,
            person,
            permission,
            target: &self.target_id,
            timestamp: SafeInteger::new(self.created_at_millis.0)
                .map_err(|_| bad_value("signin_change_records.created_at"))?,
            allowance: None,
        })
    }
}

type OriginValues<'origin> = (&'static str, Option<&'origin str>, Option<&'origin str>);

fn origin_values(origin: &OrganizationChangeOrigin) -> Result<OriginValues<'_>, StoreFailure> {
    Ok(match origin {
        OrganizationChangeOrigin::SignInProvisioning {} => ("signInProvisioning", None, None),
        OrganizationChangeOrigin::Automatic {} => ("automatic", None, None),
        OrganizationChangeOrigin::Person {
            person_id,
            permission_checked,
        } => {
            if person_id.is_empty() || permission_checked.is_empty() {
                return Err(bad_value("signin_change_records.origin"));
            }
            (
                "person",
                Some(person_id.as_str()),
                Some(permission_checked.as_str()),
            )
        }
    })
}

pub fn insert_machine_allowance_change(
    record: &MachineAllowanceChange,
) -> Result<GuardedStatement, StoreFailure> {
    insert_allowance_record(record, MACHINE_ALLOWANCE_CHANGE_KIND)
}

/// The receipt of a person's request that left the pair as it was.
pub fn insert_machine_allowance_receipt(
    record: &MachineAllowanceChange,
) -> Result<GuardedStatement, StoreFailure> {
    insert_allowance_record(record, MACHINE_ALLOWANCE_UNCHANGED_KIND)
}

fn insert_allowance_record(
    record: &MachineAllowanceChange,
    kind: &'static str,
) -> Result<GuardedStatement, StoreFailure> {
    let id = record.id.to_string();
    private_id(&id)?;
    let (origin, person, permission) = origin_values(&record.origin)?;
    Ok(insert_audit(AuditInput {
        id,
        request: record.request_id.as_str(),
        kind,
        origin,
        person,
        permission,
        target: record.machine_id.as_str(),
        timestamp: SafeInteger::new(record.created_at_millis.0)
            .map_err(|_| corrupt("created_at", "invalid millisecond"))?,
        allowance: Some(AuditAllowanceFields {
            workspace: record.workspace_id.as_str(),
            state: record.state.as_str(),
        }),
    }))
}

pub fn insert(record: &OrganizationChangeRecord) -> Result<GuardedStatement, StoreFailure> {
    Ok(insert_audit(record.insert_values()?))
}

// The stamp executor and the CentralStore batch bind the same ordered values.
// SQLite's checked witness describes the arity of this shared argument list.
macro_rules! change_record_bindings {
    ($audit:ident, $bind:ident) => {
        $bind!(
            "src/queries/insert_change_record.sql",
            [
                Text($audit.id),
                Text($audit.request.to_owned()),
                Text($audit.kind.to_owned()),
                Text($audit.origin.to_owned()),
                OptionalText($audit.person.map(str::to_owned)),
                OptionalText($audit.permission.map(str::to_owned)),
                Text($audit.target.to_owned()),
                Integer($audit.timestamp),
                Integer($audit.timestamp),
                OptionalText($audit.allowance.map(|fields| fields.workspace.to_owned())),
                OptionalText($audit.allowance.map(|fields| fields.state.to_owned())),
            ]
        )
    };
}

macro_rules! guarded_change_record {
    ($file:literal, [$($kind:ident($value:expr)),* $(,)?]) => {{
        #[cfg(all(test, not(target_arch = "wasm32")))]
        let _ = sqlx::query_file!(
            $file $(, guarded_change_record!(@parameter $value))*
        );
        exact(
            include_str!(concat!("../", $file)),
            vec![$(guarded_change_record!(@value $kind $value)),*],
        )
    }};
    (@parameter $value:expr) => {{
        let _ = stringify!($value);
        0_i64
    }};
    (@value Text $value:expr) => { SqlValue::Text($value) };
    (@value OptionalText $value:expr) => { $value.map_or(SqlValue::Null, SqlValue::Text) };
    (@value Integer $value:expr) => { SqlValue::Integer($value) };
}

macro_rules! sqlx_change_record {
    ($file:literal, [$($kind:ident($value:expr)),* $(,)?]) => {
        sqlx::query::<DB>(include_str!(concat!("../", $file)))
            $(.bind(sqlx_change_record!(@value $kind $value)))*
    };
    (@value Text $value:expr) => { $value };
    (@value OptionalText $value:expr) => { $value };
    (@value Integer $value:expr) => { $value.get() };
}

fn insert_audit(audit: AuditInput<'_>) -> GuardedStatement {
    change_record_bindings!(audit, guarded_change_record)
}

impl AuditInput<'_> {
    pub(crate) fn insert_query<DB>(self) -> Query<'static, DB, DB::Arguments>
    where
        DB: Database,
        DB::Arguments: IntoArguments<DB>,
        String: Type<DB> + for<'q> Encode<'q, DB>,
        Option<String>: Type<DB> + for<'q> Encode<'q, DB>,
        i64: Type<DB> + for<'q> Encode<'q, DB>,
    {
        let audit = self;
        change_record_bindings!(audit, sqlx_change_record)
    }
}

fn optional_text(
    rows: &ReadOutcome,
    row: &[SqlValue],
    name: &str,
) -> Result<Option<String>, StoreFailure> {
    match column(rows, row, name)? {
        SqlValue::Null => Ok(None),
        SqlValue::Text(value) => Ok(Some(value.clone())),
        _ => Err(bad_value(name)),
    }
}
struct StoredChangeRow {
    id: String,
    request_id: String,
    kind: String,
    origin: String,
    actor_person_id: Option<String>,
    permission_checked: Option<String>,
    target_id: String,
    created_at: i64,
    workspace_id: Option<String>,
    allowance_state: Option<String>,
}

fn decode(rows: &ReadOutcome, row: &[SqlValue]) -> Result<StoredOrganizationChange, StoreFailure> {
    let SqlValue::Integer(created_at) = column(rows, row, "created_at")? else {
        return Err(corrupt("created_at", "expected a stored millisecond"));
    };
    StoredChangeRow {
        id: string(rows, row, "id")?.to_owned(),
        request_id: string(rows, row, "request_id")?.to_owned(),
        kind: string(rows, row, "kind")?.to_owned(),
        origin: string(rows, row, "origin")?.to_owned(),
        actor_person_id: optional_text(rows, row, "actor_person_id")?,
        permission_checked: optional_text(rows, row, "permission_checked")?,
        target_id: string(rows, row, "target_id")?.to_owned(),
        created_at: created_at.get(),
        workspace_id: optional_text(rows, row, "workspace_id")?,
        allowance_state: optional_text(rows, row, "allowance_state")?,
    }
    .decode()
}

impl StoredChangeRow {
    fn decode(self) -> Result<StoredOrganizationChange, StoreFailure> {
        let id = private_id(&self.id)?;
        let request_id = self.request_id.try_into()?;
        let created_at_millis = self
            .created_at
            .try_into()
            .map_err(|_| corrupt("created_at", "invalid millisecond"))?;
        let origin = match (
            self.origin.as_str(),
            self.actor_person_id,
            self.permission_checked,
        ) {
            ("signInProvisioning", None, None) => OrganizationChangeOrigin::SignInProvisioning {},
            ("automatic", None, None) => OrganizationChangeOrigin::Automatic {},
            ("person", Some(person_id), Some(permission_checked))
                if !person_id.is_empty() && !permission_checked.is_empty() =>
            {
                OrganizationChangeOrigin::Person {
                    person_id,
                    permission_checked,
                }
            }
            _ => return Err(bad_value("signin_change_records.origin")),
        };
        let target_id = self.target_id;
        if target_id.is_empty() {
            return Err(bad_value("signin_change_records.target_id"));
        }
        let unchanged = self.kind == MACHINE_ALLOWANCE_UNCHANGED_KIND;
        if unchanged || self.kind == MACHINE_ALLOWANCE_CHANGE_KIND {
            let machine_id = target_id
                .try_into()
                .map_err(|_| corrupt("target_id", "invalid machine id"))?;
            let workspace_id = self
                .workspace_id
                .ok_or_else(|| corrupt("workspace_id", "missing workspace id"))?
                .try_into()
                .map_err(|_| corrupt("workspace_id", "invalid workspace id"))?;
            let state = MachineAllowanceState::from_stored(
                self.allowance_state
                    .as_deref()
                    .ok_or_else(|| corrupt("allowance_state", "missing allowance state"))?,
            )?;
            let change = MachineAllowanceChange {
                id,
                request_id,
                origin,
                machine_id,
                workspace_id,
                state,
                created_at_millis,
            };
            return Ok(if unchanged {
                StoredOrganizationChange::MachineAllowanceUnchanged(change)
            } else {
                StoredOrganizationChange::MachineAllowanceChanged(change)
            });
        }
        let kind = OrganizationChangeKind::parse(&self.kind)?;
        if self.workspace_id.is_some() {
            return Err(corrupt("workspace_id", "unexpected allowance workspace"));
        }
        if self.allowance_state.is_some() {
            return Err(corrupt("allowance_state", "unexpected allowance state"));
        }
        let record = OrganizationChangeRecord {
            id,
            request_id,
            kind,
            origin,
            target_id,
            created_at_millis,
        };
        record.validate_renewal_digest()?;
        Ok(StoredOrganizationChange::TargetedChange(record))
    }
}
mod change_reads;
pub use change_reads::{read_machine_supersession, read_operation_changes, read_page};

#[cfg(test)]
#[path = "organization_change_test.rs"]
mod tests;
