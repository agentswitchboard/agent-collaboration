//! Physical crash cuts for the V3 witness: the object holds at a named point
//! of its approval commit on a fetch the Node fixture never answers, until the
//! test kills the workerd process with OS `SIGKILL`.
use serde::Deserialize;
use worker::{Env, Fetcher, send::SendWrapper};

use super::WitnessFailure;

/// The Node fixture's barrier service; absent in every other bundle use.
const CRASH_CUT_BINDING: &str = "TEST_APPROVAL_CRASH_CUT";

/// Where the object stops in the applying commit.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(super) enum WitnessCrashCut {
    /// Every write applied inside the open storage transaction.
    BeforeCommit,
    /// The storage transaction committed; the reply is withheld.
    AfterCommit,
}

impl WitnessCrashCut {
    const fn path(self) -> &'static str {
        match self {
            Self::BeforeCommit => "before-commit",
            Self::AfterCommit => "after-commit",
        }
    }
}

pub(super) struct ArmedCrashCut {
    cut: WitnessCrashCut,
    barrier: SendWrapper<Fetcher>,
}

impl ArmedCrashCut {
    pub(super) fn arm(
        env: &Env,
        cut: Option<WitnessCrashCut>,
    ) -> Result<Option<Self>, WitnessFailure> {
        cut.map(|cut| {
            env.service(CRASH_CUT_BINDING)
                .map(|barrier| Self {
                    cut,
                    barrier: SendWrapper::new(barrier),
                })
                .map_err(|_| WitnessFailure::CrashCut)
        })
        .transpose()
    }

    /// Holds when armed for `at`. The fixture never answers the barrier, so
    /// any return means the cut was not held, and the apply fails.
    pub(super) async fn hold_at(
        armed: Option<&Self>,
        at: WitnessCrashCut,
    ) -> Result<(), WitnessFailure> {
        let Some(armed) = armed.filter(|armed| armed.cut == at) else {
            return Ok(());
        };
        let url = format!("https://approval-crash-cut.test/{}", at.path());
        let answered = worker::send::SendFuture::new(armed.barrier.fetch(url, None)).await;
        worker::console_warn!("approval crash cut released: {:?}", answered.is_ok());
        Err(WitnessFailure::CrashCut)
    }
}
