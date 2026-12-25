use std::{io, sync::Arc, time::Duration};

use reqwest::{
    Client, StatusCode,
    header::{RETRY_AFTER, USER_AGENT},
};
use router_clock::{RuntimeClock, timeout_at};
use state_machine_core::StateMachine;
use zeroize::Zeroizing;

use crate::{
    DeviceLoginInstructions, FleetCredentialError, FleetCredentialStore, FleetLoginError,
    FleetTarget, TokenExchangeError,
    device_login_answers::{
        DeviceAuthorization, DeviceCodeSecret, classify_status, decode_device_authorization,
        decode_poll_error, sign_in_unavailable,
    },
    device_login_machine::{
        DeviceLoginEffect as Effect, DeviceLoginEnd as End, DeviceLoginEvent as Event,
        DeviceLoginMachine, DeviceLoginState as State, DevicePollOutcome as Poll, DevicePollWindow,
        MAX_AUTHORIZATION_BUDGET,
    },
    dpop_proof::{DpopKey, ProofRequest},
    fleet_credential::{
        FleetTokenExchange, decode_and_verify_token_response, encode_login, load_item, save_item,
    },
    sign_in_body::{BodyError, read_bounded_body},
};

const START_REQUEST_BUDGET: Duration = Duration::from_secs(30);
const POLL_REQUEST_BUDGET: Duration = Duration::from_secs(30);
const DEVICE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";
/// Sent only when a login starts, so the approval page can show who asks.
const LOGIN_USER_AGENT: &str = concat!("codex-router/", env!("CARGO_PKG_VERSION"));

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DeviceLoginProgress {
    Unavailable,
    Recovered,
    RetryingSave,
}

pub(crate) async fn login(
    http: &Client,
    target: &FleetTarget,
    store: Arc<dyn FleetCredentialStore>,
    clock: &dyn RuntimeClock,
    show_instructions: impl FnOnce(&DeviceLoginInstructions, Duration) -> io::Result<()>,
    mut progress: impl FnMut(DeviceLoginProgress),
) -> Result<(), FleetLoginError> {
    // Preserve the exact bytes, including an item this version cannot decode.
    let expected = load_item(store.clone()).await?;
    let (key, private_key) = DpopKey::generate()?;
    let thumbprint = key.thumbprint()?;
    let dispatched = clock.monotonic_now();
    let authorization = timeout_at(
        clock,
        dispatched.after(START_REQUEST_BUDGET),
        start_authorization(http, target),
    )
    .await
    .map_err(|_| FleetLoginError::Deadline)??;
    let lifetime = authorization.expires_in.min(MAX_AUTHORIZATION_BUDGET);
    let (mut state, effects) = step(
        State::Starting,
        Event::Started {
            dispatched,
            arrived: clock.monotonic_now(),
            interval: authorization.interval,
            expires_in: authorization.expires_in,
        },
    )?;
    if effects == [Effect::ShowInstructions] {
        show_instructions(&authorization.instructions, lifetime)
            .map_err(|_| FleetLoginError::ShowInstructions)?;
    }

    let endpoint = PollEndpoint {
        http,
        target,
        clock,
        key: &key,
        thumbprint: &thumbprint,
        device_code: &authorization.device_code,
    };
    let mut unavailable = false;
    let mut missing_reply = false;
    loop {
        let window = match state {
            State::Waiting(window) => window,
            State::Ended(reason) => {
                return Err(login_error(reason, lifetime, missing_reply, unavailable));
            }
            State::LoggedIn => return Ok(()),
            State::Starting | State::Polling(_) | State::Saving => {
                return Err(FleetLoginError::InvalidDeviceResponse);
            }
        };
        clock.sleep_until(window.wake_at()).await;
        let (next, effects) = step(state, Event::Woke(clock.monotonic_now()))?;
        state = next;
        let (State::Polling(window), [Effect::PollToken]) = (state, effects.as_slice()) else {
            continue;
        };
        let answer = endpoint.poll(window, &mut missing_reply).await?;
        let outcome = match &answer {
            Ok(_) => Poll::Approved,
            Err(outcome) => *outcome,
        };
        let now = clock.monotonic_now();
        let (next, effects) = step(state, Event::PollSettled { now, outcome })?;
        state = next;
        if matches!(outcome, Poll::Pending | Poll::SlowDown) {
            missing_reply = false;
        }
        let outage = matches!(outcome, Poll::Unavailable { .. });
        if outage != unavailable {
            unavailable = outage;
            if outage && matches!(state, State::Waiting(_)) {
                progress(DeviceLoginProgress::Unavailable);
            } else if !outage {
                progress(DeviceLoginProgress::Recovered);
            }
        }
        if effects == [Effect::SaveCredential] {
            let tokens = answer.map_err(|_| FleetLoginError::InvalidDeviceResponse)?;
            let replacement = encode_login(private_key, tokens)?;
            let result =
                save_approved_login(store, expected, replacement, clock, &mut progress).await;
            return match step(state, Event::SaveSettled(result))?.0 {
                State::LoggedIn => Ok(()),
                State::Ended(reason) => {
                    Err(login_error(reason, lifetime, missing_reply, unavailable))
                }
                _ => Err(FleetLoginError::InvalidDeviceResponse),
            };
        }
    }
}

fn step(state: State, event: Event) -> Result<(State, Vec<Effect>), FleetLoginError> {
    DeviceLoginMachine::transition(&state, event)
        .map_err(|_| FleetLoginError::InvalidDeviceResponse)
}

fn login_error(
    end: End,
    lifetime: Duration,
    missing_reply: bool,
    unavailable: bool,
) -> FleetLoginError {
    let minutes = lifetime.as_secs() / 60;
    match end {
        End::Denied => FleetLoginError::Denied,
        End::Refused(reason @ ("invalid_grant" | "invalid_dpop_proof")) if missing_reply => {
            FleetLoginError::AnswerLost(reason)
        }
        End::Refused("invalid_dpop_proof") => FleetLoginError::ProofRefused,
        End::Refused(reason) => FleetLoginError::Refused(reason),
        End::Expired if missing_reply => FleetLoginError::AnswerLost("code expired"),
        End::Expired if unavailable => FleetLoginError::UnreachableUntilExpiry { minutes },
        End::Expired => FleetLoginError::Expired { minutes },
        End::TokenError(error) => FleetCredentialError::Exchange(error).into(),
        End::SaveFailed(error) => error.into(),
    }
}

async fn start_authorization(
    http: &Client,
    target: &FleetTarget,
) -> Result<DeviceAuthorization, FleetLoginError> {
    let mut response = http
        .post(target.device_authorization_url())
        .header(USER_AGENT, LOGIN_USER_AGENT)
        .form(&[
            ("client_id", target.client_id()),
            ("organization_id", target.organization().as_str()),
            ("resource", target.admin_audience()),
            ("scope", "fleet:admin offline_access"),
        ])
        .send()
        .await
        .map_err(|_| FleetLoginError::StartTransport)?;
    let status = response.status();
    if sign_in_unavailable(status) {
        return Err(FleetLoginError::StartUnavailable(status));
    }
    if status != StatusCode::OK {
        return Err(FleetLoginError::StartRefused(status));
    }
    let body = read_bounded_body(&mut response)
        .await
        .map_err(|error| match error {
            BodyError::Interrupted => FleetLoginError::StartTransport,
            BodyError::Oversized => FleetLoginError::InvalidDeviceResponse,
        })?;
    decode_device_authorization(&body, target)
}

struct PollEndpoint<'a> {
    http: &'a Client,
    target: &'a FleetTarget,
    clock: &'a dyn RuntimeClock,
    key: &'a DpopKey,
    thumbprint: &'a str,
    device_code: &'a DeviceCodeSecret,
}

impl PollEndpoint<'_> {
    async fn poll(
        &self,
        window: DevicePollWindow,
        missing_reply: &mut bool,
    ) -> Result<Result<FleetTokenExchange, Poll>, FleetLoginError> {
        let url = self.target.token_url();
        let proof = self
            .key
            .proof(ProofRequest::TokenEndpoint, &url, self.clock)?;
        let request = self.http.post(url).header("dpop", proof).form(&[
            ("grant_type", DEVICE_GRANT),
            ("client_id", self.target.client_id()),
            ("device_code", self.device_code.expose()),
            ("resource", self.target.admin_audience()),
        ]);
        let now = self.clock.monotonic_now();
        if now >= window.deadline {
            return Ok(Err(Poll::Expired));
        }
        let deadline = now.after(POLL_REQUEST_BUDGET).min(window.reply_deadline());
        let unavailable = Poll::Unavailable { retry_after: None };
        let exchange = async {
            let mut response = request.send().await.map_err(|error| {
                *missing_reply |= !error.is_connect();
                unavailable
            })?;
            match response.status() {
                StatusCode::OK => {
                    let body =
                        read_bounded_body(&mut response)
                            .await
                            .map_err(|error| match error {
                                BodyError::Interrupted => {
                                    *missing_reply = true;
                                    unavailable
                                }
                                BodyError::Oversized => {
                                    Poll::TokenError(TokenExchangeError::InvalidResponse)
                                }
                            })?;
                    decode_and_verify_token_response(&body, self.target, self.thumbprint)
                        .map_err(Poll::TokenError)
                }
                StatusCode::BAD_REQUEST => {
                    let body =
                        read_bounded_body(&mut response)
                            .await
                            .map_err(|error| match error {
                                BodyError::Interrupted => unavailable,
                                BodyError::Oversized => Poll::Refused("invalid response"),
                            })?;
                    Err(decode_poll_error(&body))
                }
                status => Err(classify_status(
                    status,
                    response
                        .headers()
                        .get(RETRY_AFTER)
                        .and_then(|v| v.to_str().ok()),
                    self.clock.utc_now().into(),
                )),
            }
        };
        match timeout_at(self.clock, deadline, exchange).await {
            Ok(answer) => Ok(answer),
            Err(_) => {
                *missing_reply = true;
                Ok(Err(unavailable))
            }
        }
    }
}

/// Keep the approved item in memory. Never repeat redemption or adopt a newer CAS baseline.
async fn save_approved_login(
    store: Arc<dyn FleetCredentialStore>,
    expected: Option<Zeroizing<Vec<u8>>>,
    replacement: Zeroizing<Vec<u8>>,
    clock: &dyn RuntimeClock,
    progress: &mut impl FnMut(DeviceLoginProgress),
) -> Result<(), FleetCredentialError> {
    let mut pause = Duration::from_secs(1);
    loop {
        match save_item(store.clone(), expected.clone(), replacement.clone()).await {
            Err(FleetCredentialError::Save) => {
                if pause == Duration::from_secs(1) {
                    progress(DeviceLoginProgress::RetryingSave);
                }
                clock.sleep_for(pause).await;
                pause = (pause * 2).min(Duration::from_secs(30));
            }
            result => return result,
        }
    }
}
