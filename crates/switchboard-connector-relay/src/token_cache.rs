//! One token per session and workspace, in memory only. Calls of a session that come together
//! share one request to sign-in; calls of different sessions never share anything.

use futures_util::{
    FutureExt as _,
    future::{BoxFuture, Shared},
};
use router_clock::{ClockInstant, RuntimeClock};
use std::{
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, SystemTime},
};
use switchboard_message_system::machine_token_port::{MachineTokenRefusal, MachineTokenVersion};
use tokio::{sync::oneshot, task::AbortHandle};
use url::Url;

use collaboration_protocol::SessionRef;

use crate::{
    ConnectorSession, MachineAccess, MachineAccessTokens, MintedToken, SessionConnectorTokens,
    SignInRefusal, TokenText, portal_address::PortalAddress,
    token_request_queue::TokenRequestQueue,
};

/// A token is not used in its last seconds, when it could end on the way.
const LAST_SECONDS: Duration = Duration::from_secs(30);
/// One that arrives with less than this is used to its end, so renewing it cannot loop.
const SHORT_LIFETIME: Duration = Duration::from_secs(60);
/// Sign-in never lets a connector token outlive the machine token it was asked with.
const MACHINE_TOKEN_RESERVE: Duration = Duration::from_secs(5 * 60);
pub(crate) const REPEATS: u32 = 5;
pub(crate) const DEFAULT_RETRY: Duration = Duration::from_secs(5);
/// A longer wait is the agent's to decide.
pub(crate) const LONGEST_RETRY: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum TokenUnavailable {
    MachineToken(MachineTokenRefusal),
    SignIn(SignInRefusal),
    PortalAddressRefused,
    /// The session ended or changed while the token was asked for.
    Abandoned,
}

/// Names one token without showing it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct TokenSerial(u64);

#[derive(Debug)]
pub(crate) struct SessionToken {
    pub(crate) serial: TokenSerial,
    pub(crate) text: TokenText,
    pub(crate) portal_url: Url,
    /// Both clocks: the elapsed one can stand still while the Mac sleeps.
    usable_until: ClockInstant,
    usable_until_utc: SystemTime,
}

type Minted = Result<Arc<SessionToken>, TokenUnavailable>;

struct Entry {
    owner: SessionRef,
    session: ConnectorSession,
    phase: Phase,
}

enum Phase {
    Minting {
        serial: TokenSerial,
        minted: Shared<BoxFuture<'static, Minted>>,
        request: AbortHandle,
    },
    Live(Arc<SessionToken>),
}

impl Drop for Phase {
    fn drop(&mut self) {
        if let Self::Minting { request, .. } = self {
            request.abort();
        }
    }
}

#[derive(Default)]
struct Entries {
    held: Vec<Entry>,
    last_serial: u64,
}

pub(crate) struct SessionTokens {
    minter: Arc<Minter>,
    entries: Arc<Mutex<Entries>>,
}

struct Minter {
    machine_tokens: Arc<dyn MachineAccessTokens>,
    session_tokens: Arc<dyn SessionConnectorTokens>,
    clock: Arc<dyn RuntimeClock>,
    queue: TokenRequestQueue,
    address: PortalAddress,
    /// The machine token already renewed for its short life; it is not renewed again for that.
    short_lived: Mutex<Option<MachineTokenVersion>>,
}

impl SessionTokens {
    pub(crate) fn new(
        machine_tokens: Arc<dyn MachineAccessTokens>,
        session_tokens: Arc<dyn SessionConnectorTokens>,
        clock: Arc<dyn RuntimeClock>,
    ) -> Self {
        Self {
            minter: Arc::new(Minter {
                machine_tokens,
                session_tokens,
                queue: TokenRequestQueue::new(clock.clone()),
                clock,
                address: PortalAddress::default(),
                short_lived: Mutex::default(),
            }),
            entries: Arc::default(),
        }
    }

    /// The live token of `session`, or a new one when there is none or the Portal refused it.
    pub(crate) async fn token(
        &self,
        owner: &SessionRef,
        session: &ConnectorSession,
        refused: Option<TokenSerial>,
    ) -> Minted {
        let minted = {
            let mut entries = self.entries();
            // An agent session has one registration at a time; an earlier one is over.
            entries
                .held
                .retain(|entry| entry.owner != *owner || entry.session == *session);
            let found = entries
                .held
                .iter()
                .position(|entry| entry.owner == *owner)
                .and_then(|index| entries.held.get(index));
            match found.map(|entry| &entry.phase) {
                Some(Phase::Minting { minted, .. }) => minted.clone(),
                Some(Phase::Live(token))
                    if refused != Some(token.serial) && self.minter.usable(token) =>
                {
                    return Ok(token.clone());
                }
                Some(Phase::Live(_)) | None => self.start(&mut entries, owner, session),
            }
        };
        minted.await
    }

    /// The request settles its own entry when it ends, whether or not a call still waits for
    /// it: a call that comes later finds a live token or nothing, never an old refusal.
    fn start(
        &self,
        entries: &mut Entries,
        owner: &SessionRef,
        session: &ConnectorSession,
    ) -> Shared<BoxFuture<'static, Minted>> {
        entries.last_serial += 1;
        let serial = TokenSerial(entries.last_serial);
        let (minter, asked) = (self.minter.clone(), session.clone());
        let held = Arc::downgrade(&self.entries);
        let (tell, told) = oneshot::channel();
        let request = tokio::spawn(async move {
            let minted = minter.mint(serial, asked).await;
            if let Some(entries) = held.upgrade() {
                settle(&mut lock(&entries), serial, &minted);
            }
            let _nobody_waits = tell.send(minted);
        });
        let minted = async move { told.await.unwrap_or(Err(TokenUnavailable::Abandoned)) }
            .boxed()
            .shared();
        entries.held.retain(|entry| entry.owner != *owner);
        entries.held.push(Entry {
            owner: owner.clone(),
            session: session.clone(),
            phase: Phase::Minting {
                serial,
                minted: minted.clone(),
                request: request.abort_handle(),
            },
        });
        minted
    }

    /// Throws one token away, if it is still held.
    pub(crate) fn forget(&self, serial: TokenSerial) {
        self.entries()
            .held
            .retain(|entry| !matches!(&entry.phase, Phase::Live(token) if token.serial == serial));
    }

    /// Whose tokens are held or asked for now.
    pub(crate) fn owners(&self) -> Vec<(SessionRef, ConnectorSession)> {
        self.entries()
            .held
            .iter()
            .map(|entry| (entry.owner.clone(), entry.session.clone()))
            .collect()
    }

    /// Throws away what is held or asked for `session`; a request under way is given up.
    pub(crate) fn discard(&self, session: &ConnectorSession) {
        self.entries()
            .held
            .retain(|entry| entry.session != *session);
    }

    fn entries(&self) -> MutexGuard<'_, Entries> {
        lock(&self.entries)
    }
}

fn lock(entries: &Mutex<Entries>) -> MutexGuard<'_, Entries> {
    entries.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Turns the request `serial` into its token, or into nothing when it was refused.
fn settle(entries: &mut Entries, serial: TokenSerial, minted: &Minted) {
    let Some(index) = entries.held.iter().position(
        |entry| matches!(&entry.phase, Phase::Minting { serial: held, .. } if *held == serial),
    ) else {
        return;
    };
    match minted {
        Ok(token) => {
            if let Some(entry) = entries.held.get_mut(index) {
                entry.phase = Phase::Live(token.clone());
            }
        }
        Err(_) => {
            entries.held.swap_remove(index);
        }
    }
}

impl Minter {
    fn usable(&self, token: &SessionToken) -> bool {
        self.clock.monotonic_now() < token.usable_until
            && SystemTime::from(self.clock.utc_now()) < token.usable_until_utc
    }

    async fn mint(&self, serial: TokenSerial, session: ConnectorSession) -> Minted {
        let mut repeats = 0;
        let mut refused_machine_token = None;
        let mut renewed = false;
        loop {
            self.queue.turn().await;
            let answer = match self
                .machine_access(&session, refused_machine_token.take())
                .await
            {
                Ok(access) => match self.session_tokens.mint(&session, &access).await {
                    Err(SignInRefusal::MachineTokenInvalid) if !renewed => {
                        renewed = true;
                        refused_machine_token = Some(access.version);
                        continue;
                    }
                    answer => answer.map_err(TokenUnavailable::SignIn),
                },
                Err(refusal) => Err(TokenUnavailable::MachineToken(refusal)),
            };
            let (unavailable, retry_after) = match answer {
                Ok(minted) => return self.accept(serial, &session, minted),
                Err(later @ TokenUnavailable::SignIn(SignInRefusal::TryLater { retry_after })) => {
                    (later, retry_after.unwrap_or(DEFAULT_RETRY))
                }
                Err(
                    later @ TokenUnavailable::MachineToken(MachineTokenRefusal::SignInUnavailable {
                        retry_after,
                    }),
                ) => (later, retry_after),
                Err(final_answer) => return Err(final_answer),
            };
            if repeats == REPEATS || retry_after > LONGEST_RETRY {
                return Err(unavailable);
            }
            repeats += 1;
            self.clock.sleep_for(retry_after).await;
        }
    }

    async fn machine_access(
        &self,
        session: &ConnectorSession,
        refused: Option<MachineTokenVersion>,
    ) -> Result<MachineAccess, MachineTokenRefusal> {
        let access = self
            .machine_tokens
            .access(&session.enrollment, refused)
            .await?;
        let left = access
            .usable_until
            .saturating_duration_since(self.clock.monotonic_now());
        let renewed_before = *self.short_lived() == Some(access.version);
        if left >= MACHINE_TOKEN_RESERVE || refused.is_some() || renewed_before {
            return Ok(access);
        }
        // The one at hand still works for its last minutes if a new one is not to be had.
        let newer = self
            .machine_tokens
            .access(&session.enrollment, Some(access.version))
            .await
            .unwrap_or(access);
        *self.short_lived() = Some(newer.version);
        Ok(newer)
    }

    fn short_lived(&self) -> MutexGuard<'_, Option<MachineTokenVersion>> {
        self.short_lived
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn accept(
        &self,
        serial: TokenSerial,
        session: &ConnectorSession,
        minted: MintedToken,
    ) -> Minted {
        let portal_url = self
            .address
            .accept(minted.portal_url, &session.workspace_id)
            .map_err(|_| TokenUnavailable::PortalAddressRefused)?;
        let use_for = if minted.lifetime < SHORT_LIFETIME {
            minted.lifetime
        } else {
            minted.lifetime.saturating_sub(LAST_SECONDS)
        };
        let now_utc = SystemTime::from(self.clock.utc_now());
        Ok(Arc::new(SessionToken {
            serial,
            text: minted.token,
            portal_url,
            usable_until: self.clock.monotonic_now().after(use_for),
            usable_until_utc: now_utc.checked_add(use_for).unwrap_or(now_utc),
        }))
    }
}
