use super::{
    BatchOutcome, BeginMachineOnboarding, CentralStore, CeremonyIdWire, EnrollmentId,
    HarnessAccountKindWire, HarnessAccounts, HarnessMachineTarget, MachineId, MachineKeyIdWire,
    MachineOnboardingReply, OnboardingCeremonyStateWire, OnboardingChallengeWire,
    OnboardingMethodWire, PersonId, SqlValue, Statement, StoreFailure, StoreResult, UnixMillis,
    WorkspaceStores, any, batch, corrupt, encode_json, exact, format_utc_millis, harness_code,
    integer, json, number, optional, parse_harness, string, text,
};
use OnboardingCeremonyStateWire as State;
use OnboardingMethodWire as Method;

const READ: &str = include_str!("queries/read_ceremony.sql");
const INTERRUPT: &str = include_str!("queries/interrupt_ceremonies.sql");
const LAPSED: &str = include_str!("queries/expire_ceremonies.sql");
const INSERT: &str = include_str!("queries/begin_ceremony.sql");
const TRANSITION: &str = include_str!("queries/move_ceremony.sql");

const STATES: [(State, &str); 9] = [
    (State::PendingChallenge, "pending_challenge"),
    (State::ChallengeReady, "challenge_ready"),
    (State::EnvelopeRelayed, "envelope_relayed"),
    (State::Completed, "completed"),
    (State::Failed, "failed"),
    (State::Cancelled, "cancelled"),
    (State::Expired, "expired"),
    (State::MacOffline, "mac_offline"),
    (State::UnknownOutcome, "unknown_outcome"),
];
const METHODS: [(Method, &str); 4] = [
    (Method::DeviceCode, "device_code"),
    (Method::BrowserCodePaste, "browser_code_paste"),
    (Method::SetupToken, "setup_token"),
    (Method::NativeApiKey, "native_api_key"),
];
fn code<T: Eq>(table: &[(T, &'static str)], value: T) -> StoreResult<SqlValue> {
    table
        .iter()
        .find(|(v, _)| *v == value)
        .map(|(_, s)| text(s))
        .ok_or_else(|| corrupt("ceremony tag"))
}
fn decode<T: Copy>(table: &[(T, &str)], value: &str) -> StoreResult<T> {
    table
        .iter()
        .find(|(_, s)| *s == value)
        .map(|(v, _)| *v)
        .ok_or_else(|| corrupt("ceremony tag"))
}

fn valid_handoff_authorization_uri(method: Method, uri: Option<&str>) -> bool {
    match method {
        Method::DeviceCode => false,
        Method::SetupToken | Method::NativeApiKey => uri.is_none(),
        Method::BrowserCodePaste => uri.is_some_and(|raw| {
            (1..=4096).contains(&raw.len())
                && raw.bytes().all(|byte| byte.is_ascii_graphic())
                && raw.starts_with("https://")
                && url::Url::parse(raw).is_ok_and(|url| {
                    url.has_host()
                        && url.username().is_empty()
                        && url.password().is_none()
                        && url.fragment().is_none()
                })
        }),
    }
}

pub(super) struct Ceremony {
    pub id: CeremonyIdWire,
    pub run: workspace_ids::RouterRunId,
    pub machine: MachineId,
    pub enrollment: EnrollmentId,
    pub owner: PersonId,
    pub harness: HarnessAccountKindWire,
    pub method: Method,
    pub state: State,
    pub expires: UnixMillis,
    pub challenge: Option<Box<OnboardingChallengeWire>>,
    error: Option<String>,
}
impl Ceremony {
    pub fn active(&self) -> bool {
        matches!(
            self.state,
            State::PendingChallenge | State::ChallengeReady | State::EnvelopeRelayed
        )
    }
    pub fn status(self) -> MachineOnboardingReply {
        MachineOnboardingReply::Status {
            ceremony_id: self.id,
            state: self.state,
            expires_at_ms: self.expires,
            challenge: self.challenge,
            last_error_code: self.error,
        }
    }
    pub fn belongs(&self, target: &HarnessMachineTarget, owner: &PersonId) -> bool {
        self.machine == target.machine_id
            && self.enrollment == target.enrollment_id
            && &self.owner == owner
    }
    pub fn challenge_key<'a>(
        &self,
        challenge: &'a OnboardingChallengeWire,
    ) -> Option<&'a MachineKeyIdWire> {
        let (id, machine, harness, kid, expires) = match challenge {
            OnboardingChallengeWire::SealedMachineHandoff {
                ceremony_id,
                machine_id,
                harness,
                kid,
                method,
                authorization_uri,
                expires_at_ms,
                ..
            } if *method == self.method
                && valid_handoff_authorization_uri(*method, authorization_uri.as_deref()) =>
            {
                (ceremony_id, machine_id, harness, kid, expires_at_ms)
            }
            OnboardingChallengeWire::SignedDeviceCode {
                ceremony_id,
                machine_id,
                harness,
                kid,
                verification_uri,
                expires_at_ms,
                ..
            } if self.method == Method::DeviceCode
                && url::Url::parse(verification_uri).is_ok_and(|u| {
                    u.scheme() == "https"
                        && u.username().is_empty()
                        && u.password().is_none()
                        && u.query().is_none()
                        && u.fragment().is_none()
                }) =>
            {
                (ceremony_id, machine_id, harness, kid, expires_at_ms)
            }
            _ => return None,
        };
        (id == &self.id
            && machine == &self.machine
            && *harness == self.harness
            && *expires == self.expires)
            .then_some(kid)
    }
}

pub(super) enum Change {
    Ready(Box<OnboardingChallengeWire>),
    Relay,
    Complete,
    Cancel,
    Expire,
    Offline,
    Unknown,
    Fail(String),
}
impl<H: CentralStore, S: WorkspaceStores> HarnessAccounts<'_, H, S> {
    pub(super) async fn interrupt_previous_run(
        &self,
        target: &HarnessMachineTarget,
    ) -> StoreResult<()> {
        let update = any(
            INTERRUPT,
            vec![
                text(format_utc_millis(self.execution.now()?)),
                text(target.organization_id.as_str()),
                text(&target.machine_id),
                text(target.router_run_id.as_str()),
            ],
        );
        crate::central_statement_values::applied(
            self.execution
                .statement_host()
                .run_batch(batch(vec![update]))
                .await?,
        )
    }

    pub(super) async fn insert_ceremony(
        &self,
        target: &HarnessMachineTarget,
        owner: &PersonId,
        request: &BeginMachineOnboarding,
    ) -> StoreResult<bool> {
        self.interrupt_previous_run(target).await?;
        let now = self.execution.now()?;
        let stamp = text(format_utc_millis(now));
        let org = text(target.organization_id.as_str());
        let machine = text(&target.machine_id);
        let harness = text(harness_code(request.harness));
        let expire = any(
            LAPSED,
            vec![
                stamp.clone(),
                org.clone(),
                machine.clone(),
                harness.clone(),
                number(now.timestamp_millis())?,
            ],
        );
        let insert = exact(
            INSERT,
            vec![
                text(request.ceremony_id.as_str()),
                org,
                machine,
                text(target.enrollment_id.as_str()),
                text(owner),
                harness,
                code(&METHODS, request.method)?,
                request
                    .target_profile_id
                    .as_ref()
                    .map_or(SqlValue::Null, |id| text(id.as_str())),
                text(request.profile_label.as_str()),
                number(request.expires_at_ms.0)?,
                stamp,
                text(target.router_run_id.as_str()),
            ],
        );
        match self
            .execution
            .statement_host()
            .run_batch(batch(vec![expire, insert]))
            .await?
        {
            BatchOutcome::Applied { .. } => Ok(true),
            BatchOutcome::GuardFailed {
                index: 1,
                rows_affected: 0,
            } => Ok(false),
            _ => Err(StoreFailure::Unavailable),
        }
    }
    pub(super) async fn read_ceremony(&self, id: &CeremonyIdWire) -> StoreResult<Option<Ceremony>> {
        let rows = self
            .execution
            .statement_host()
            .read(Statement {
                sql: READ,
                args: vec![
                    text(id.as_str()),
                    text(self.execution.organization().as_str()),
                ],
            })
            .await?;
        let Some(r) = rows.rows.first() else {
            return Ok(None);
        };
        let s = |field| string(&rows, r, field);
        let row = Ceremony {
            id: id.clone(),
            run: s("router_run_id")?
                .parse()
                .map_err(|_| corrupt("router_run_id"))?,
            machine: s("machine_id")?
                .parse()
                .map_err(|_| corrupt("machine_id"))?,
            enrollment: s("enrollment_id")?
                .to_owned()
                .try_into()
                .map_err(|_| corrupt("enrollment_id"))?,
            owner: s("owner_person_id")?
                .parse()
                .map_err(|_| corrupt("owner_person_id"))?,
            harness: parse_harness(s("harness")?)?,
            method: decode(&METHODS, s("method")?)?,
            state: decode(&STATES, s("state")?)?,
            expires: UnixMillis::try_from(integer(&rows, r, "expires_at_ms")?)
                .map_err(|_| corrupt("expires_at_ms"))?,
            challenge: optional(&rows, r, "challenge_json")?
                .map(|v| json(v, "challenge_json"))
                .transpose()?,
            error: optional(&rows, r, "last_error_code")?.map(str::to_owned),
        };
        if (row.state == State::ChallengeReady) != row.challenge.is_some()
            || row
                .challenge
                .as_deref()
                .is_some_and(|ch| row.challenge_key(ch).is_none())
            || (row.state == State::Failed) != row.error.is_some()
            || row.error.as_deref().is_some_and(|e| !public_code(e))
        {
            return Err(corrupt("ceremony state"));
        }
        Ok(Some(row))
    }
    pub(super) async fn move_ceremony(
        &self,
        row: &mut Ceremony,
        change: Change,
    ) -> StoreResult<bool> {
        let Some(state) = transition(row.state, &change, row.error.as_deref()) else {
            return Ok(false);
        };
        if state == row.state {
            return Ok(true);
        }
        let (challenge, error) = match change {
            Change::Ready(ch) => (Some(ch), None),
            Change::Fail(code) => (None, Some(code)),
            Change::Relay
            | Change::Complete
            | Change::Cancel
            | Change::Expire
            | Change::Unknown
            | Change::Offline => (None, None),
        };
        let write = exact(
            TRANSITION,
            vec![
                code(&STATES, state)?,
                challenge
                    .as_ref()
                    .map(|v| encode_json(v, "challenge_json"))
                    .transpose()?
                    .unwrap_or(SqlValue::Null),
                error.as_ref().map_or(SqlValue::Null, text),
                text(format_utc_millis(self.execution.now()?)),
                text(row.id.as_str()),
                text(self.execution.organization().as_str()),
                text(row.enrollment.as_str()),
                code(&STATES, row.state)?,
            ],
        );
        crate::central_statement_values::applied(
            self.execution
                .statement_host()
                .run_batch(batch(vec![write]))
                .await?,
        )?;
        row.state = state;
        row.challenge = challenge;
        row.error = error;
        Ok(true)
    }
    pub(super) async fn expire_if_due(&self, row: &mut Ceremony) -> StoreResult<bool> {
        if matches!(row.state, State::PendingChallenge | State::ChallengeReady)
            && self.execution.now()?.timestamp_millis() >= row.expires.0
        {
            self.move_ceremony(row, Change::Expire).await?;
        }
        Ok(row.state == State::Expired)
    }
}
pub(super) fn public_code(code: &str) -> bool {
    (1..=64).contains(&code.len())
        && code
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

/// A replay returns the same state. A refused transition never writes.
fn transition(state: State, change: &Change, previous_error: Option<&str>) -> Option<State> {
    use State::{
        Cancelled, ChallengeReady, Completed, EnvelopeRelayed, Expired, Failed, MacOffline,
        PendingChallenge, UnknownOutcome,
    };
    match (state, change) {
        (_, Change::Complete) => Some(Completed),
        (PendingChallenge, Change::Ready(_)) => Some(ChallengeReady),
        (ChallengeReady, Change::Relay) => Some(EnvelopeRelayed),
        (PendingChallenge | ChallengeReady | EnvelopeRelayed | Cancelled, Change::Cancel) => {
            Some(Cancelled)
        }
        (PendingChallenge | ChallengeReady | Expired, Change::Expire) => Some(Expired),
        (PendingChallenge | ChallengeReady | EnvelopeRelayed, Change::Offline) => Some(MacOffline),
        (PendingChallenge | ChallengeReady | EnvelopeRelayed | UnknownOutcome, Change::Unknown) => {
            Some(UnknownOutcome)
        }
        (
            PendingChallenge | ChallengeReady | EnvelopeRelayed | UnknownOutcome | MacOffline,
            Change::Fail(code),
        ) if public_code(code) => Some(Failed),
        (Failed, Change::Fail(code)) if previous_error == Some(code.as_str()) => Some(Failed),
        _ => None,
    }
}

#[cfg(test)]
#[path = "ceremony_transition_test.rs"]
mod transition_tests;

#[cfg(test)]
#[path = "ceremony_store_test.rs"]
mod tests;
