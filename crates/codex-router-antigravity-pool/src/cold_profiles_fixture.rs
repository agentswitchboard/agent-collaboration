//! Force cold status and usage probes to overlap for both profiles.
use super::{
    AntigravityAccountPool, AntigravityCliPort, Probe, Usage, UsageBucket, bind_profiles,
    enrolled_profiles, test_clock,
};
use std::{path::Path, sync::Arc};
use tokio::sync::{Barrier, Notify};
use uuid::Uuid;

struct ColdProfiles {
    valid_remaining: f64,
    started: Barrier,
    wrong_usage_ready: Notify,
}
impl AntigravityCliPort for ColdProfiles {
    fn status<'a>(&'a self, home: &'a Path) -> Probe<'a, Option<String>> {
        Box::pin(async move {
            self.started.wait().await;
            if home.ends_with("first") {
                self.wrong_usage_ready.notified().await;
                Ok(Some("different".into()))
            } else {
                Ok(Some("second".into()))
            }
        })
    }
    fn usage<'a>(&'a self, home: &'a Path) -> Probe<'a, Usage> {
        Box::pin(async move {
            self.started.wait().await;
            let wrong = home.ends_with("first");
            if wrong {
                self.wrong_usage_ready.notify_one();
            }
            Ok(Usage {
                gemini: Some(vec![UsageBucket {
                    id: "gemini-weekly".into(),
                    window: "weekly".into(),
                    remaining_fraction: if wrong { 1.0 } else { self.valid_remaining },
                    reset_time: None,
                    disabled: false,
                }]),
                third_party: None,
            })
        })
    }
}

pub(super) async fn profiles(
    valid_remaining: f64,
) -> (tempfile::TempDir, Arc<AntigravityAccountPool>, [Uuid; 2]) {
    let (root, pool, ids) = enrolled_profiles(
        test_clock(),
        Arc::new(ColdProfiles {
            valid_remaining,
            started: Barrier::new(4),
            wrong_usage_ready: Notify::new(),
        }),
    )
    .await;
    bind_profiles(&pool, ids);
    (root, pool, ids)
}
