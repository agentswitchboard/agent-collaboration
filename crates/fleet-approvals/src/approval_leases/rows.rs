//! Decode one Central lease, including columns whose meaning depends on its phase.
use crate::approval_lease_lifecycle::{LeaseStanding, StoredLease, terminal_state};
use approval_request_protocol::{
    ApprovalLeaseDurationPreset as Preset, ApprovalLeaseEndedReason as Reason,
    ApprovalLeaseState as State, ApprovalLeaseTarget as Target, ApprovalLeaseView, CentralTime,
};
use central_storage::{ReadOutcome, SqlValue, StoreFailure};
use fleet_identity_protocol::OrganizationId;
use fleet_runtime_ports::{
    stored_values::{column, string},
    workspace_decode_error::corrupt,
};
use workspace_ids::WorkspaceId;
use workspace_model::workspace_membership::MembershipGeneration;

pub(crate) const RETENTION_MS: i64 = 604_800_000;

pub(crate) struct LeaseRow<'a>(pub &'a ReadOutcome, pub &'a [SqlValue]);

impl<'a> LeaseRow<'a> {
    pub fn text(&self, field: &str) -> Result<&'a str, StoreFailure> {
        string(self.0, self.1, field)
    }

    pub fn optional_text(&self, field: &str) -> Result<Option<&'a str>, StoreFailure> {
        match column(self.0, self.1, field)? {
            SqlValue::Null => Ok(None),
            SqlValue::Text(value) => Ok(Some(value)),
            _ => Err(corrupt(field)),
        }
    }

    pub fn number(&self, field: &str) -> Result<i64, StoreFailure> {
        let SqlValue::Integer(value) = column(self.0, self.1, field)? else {
            return Err(corrupt(field));
        };
        Ok(value.get())
    }

    fn epoch(&self, field: &str) -> Result<std::num::NonZeroU64, StoreFailure> {
        u64::try_from(self.number(field)?)
            .ok()
            .and_then(std::num::NonZeroU64::new)
            .ok_or_else(|| corrupt(field))
    }

    pub fn time(&self, field: &str) -> Result<Option<CentralTime>, StoreFailure> {
        if matches!(column(self.0, self.1, field)?, SqlValue::Null) {
            return Ok(None);
        }
        CentralTime::from_timestamp_millis(self.number(field)?)
            .filter(|at| central_engine_model::supported_time(*at))
            .map(Some)
            .ok_or_else(|| corrupt(field))
    }

    /// Bulk reads join the same authority rows once per page.
    pub fn current_standing(&self) -> Result<Option<LeaseStanding>, StoreFailure> {
        use fleet_signin::person_proof::{OrganizationFloorState, PersonFloorState};
        use workspace_model::workspace_membership::{StoredMembershipColumns, WorkspacePermission};
        let (Some(org), Some(person), Some(role)) = (
            self.optional_text("org_state")?,
            self.optional_text("person_state")?,
            self.optional_text("current_role")?,
        ) else {
            return Ok(None);
        };
        let membership = StoredMembershipColumns {
            role,
            state: self.text("membership_state")?,
            membership_generation: Some(self.number("membership_generation")?),
            added_via: self.text("added_via")?,
            removed_at: self.optional_text("removed_at")?,
            removed_by_person_id: self.optional_text("removed_by_person_id")?,
        }
        .decode()
        .map_err(|column| corrupt(column.stored_name()))?;
        if OrganizationFloorState::parse(org)? != OrganizationFloorState::Active
            || PersonFloorState::parse(person)? != PersonFloorState::Active
            || !membership.active_role().is_some_and(|role| {
                role.permissions()
                    .contains(WorkspacePermission::ApproveToolCalls)
            })
        {
            return Ok(None);
        }
        Ok(Some(LeaseStanding {
            organization: self.number("org_revision")?.try_into()?,
            person: self.number("person_revision")?.try_into()?,
            membership: membership.generation,
            workspace_auth_epoch: self.epoch("workspace_auth_epoch")?,
        }))
    }

    pub fn decode_armed(&self, organization: &OrganizationId) -> Result<StoredLease, StoreFailure> {
        let lease = self.decode(organization)?;
        let _: workspace_ids::ApprovalGrantLeaseActivationId = self
            .text("activation_id")?
            .parse()
            .map_err(|_| corrupt("activation_id"))?;
        let armed_at = self
            .time("armed_at_ms")?
            .ok_or_else(|| corrupt("armed_at_ms"))?;
        if armed_at < lease.view.granted_at || armed_at >= lease.view.hard_expires_at {
            return Err(corrupt("armed_at_ms"));
        }
        Ok(lease)
    }

    pub fn decode(&self, organization: &OrganizationId) -> Result<StoredLease, StoreFailure> {
        if self.text("organization_id")? != organization.as_str() {
            return Err(corrupt("organization_id"));
        }
        let workspace_id: WorkspaceId = self
            .text("workspace_id")?
            .parse()
            .map_err(|_| corrupt("workspace_id"))?;
        let target = match (
            self.text("target_kind")?,
            self.optional_text("target_session_id")?,
        ) {
            ("workspace_root", None) => Target::WorkspaceRoot {
                workspace_id: workspace_id.clone(),
            },
            ("top_session", Some(session)) => Target::TopSession {
                workspace_id: workspace_id.clone(),
                session_id: session.parse().map_err(|_| corrupt("target_session_id"))?,
            },
            _ => return Err(corrupt("target_kind")),
        };
        let duration_preset = match self.text("duration_preset")? {
            "1h" => Preset::OneHour,
            "8h" => Preset::EightHours,
            "24h" => Preset::TwentyFourHours,
            _ => return Err(corrupt("duration_preset")),
        };
        let granted_at = self
            .time("granted_at_ms")?
            .ok_or_else(|| corrupt("granted_at_ms"))?;
        let hard_expires_at = self
            .time("hard_expires_at_ms")?
            .ok_or_else(|| corrupt("hard_expires_at_ms"))?;
        if self.number("duration_ms")? != duration_preset.duration_ms()
            || hard_expires_at.timestamp_millis() - granted_at.timestamp_millis()
                != duration_preset.duration_ms()
        {
            return Err(corrupt("hard_expires_at_ms"));
        }
        let state = match self.text("state")? {
            "pending_activation" => State::PendingActivation,
            "active" => State::Active,
            "expired" => State::Expired,
            "revoked" => State::Revoked,
            "target_ended" => State::TargetEnded,
            _ => return Err(corrupt("state")),
        };
        let ended_reason = match self.optional_text("ended_reason")? {
            None => None,
            Some("hard_expiry") => Some(Reason::HardExpiry),
            Some("router_expired") => Some(Reason::RouterExpired),
            Some("revoked_by_person") => Some(Reason::RevokedByPerson),
            Some("authority_standing_changed") => Some(Reason::AuthorityStandingChanged),
            Some("target_session_ended") => Some(Reason::TargetSessionEnded),
            Some("router_run_retired") => Some(Reason::RouterRunRetired),
            Some(_) => return Err(corrupt("ended_reason")),
        };
        let ended_at = self.time("ended_at_ms")?;
        let count_column = if self
            .0
            .columns
            .iter()
            .any(|name| name == "armed_run_count!: i64")
        {
            "armed_run_count!: i64"
        } else {
            "armed_run_count"
        };
        let armed_run_count =
            u16::try_from(self.number(count_column)?).map_err(|_| corrupt("armed_run_count"))?;
        if state != State::Active && armed_run_count != 0 {
            return Err(corrupt("armed_run_count"));
        }
        match (ended_at, ended_reason, self.time("erase_after_ms")?) {
            (None, None, None) if matches!(state, State::PendingActivation | State::Active) => {}
            (Some(at), Some(reason), Some(erase))
                if terminal_state(reason) == state
                    && at >= granted_at
                    && (reason != Reason::HardExpiry || at >= hard_expires_at)
                    && erase.timestamp_millis() - at.timestamp_millis() == RETENTION_MS => {}
            _ => return Err(corrupt("approval_grant_leases.ending")),
        }
        Ok(StoredLease {
            issuer: LeaseStanding {
                organization: self.number("issuer_org_revision")?.try_into()?,
                person: self.number("issuer_person_revision")?.try_into()?,
                workspace_auth_epoch: self.epoch("issuer_workspace_auth_epoch")?,
                membership: MembershipGeneration::from_stored(
                    self.number("issuer_membership_generation")?,
                )
                .map_err(|_| corrupt("issuer_membership_generation"))?,
            },
            view: ApprovalLeaseView {
                approval_grant_lease_id: self
                    .text("approval_grant_lease_id")?
                    .parse()
                    .map_err(|_| corrupt("approval_grant_lease_id"))?,
                issuer_person_id: self
                    .text("issuer_person_id")?
                    .parse()
                    .map_err(|_| corrupt("issuer_person_id"))?,
                workspace_id,
                target,
                duration_preset,
                granted_at,
                hard_expires_at,
                state,
                ended_at,
                ended_reason,
                armed_run_count,
            },
        })
    }
}
