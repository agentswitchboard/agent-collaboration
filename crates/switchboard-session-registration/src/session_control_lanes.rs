//! Keep explicit changes ordered per target. A reconnect walk can span
//! several pages: a command completed during that walk wins over its older page.
use collaboration_protocol::SessionRef;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::{Arc, Mutex, PoisonError, Weak},
};
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};
use workspace_ids::CentralSessionId;

#[derive(Clone, Default)]
pub(super) struct SessionControlLanes(Arc<Mutex<ControlTable>>);

#[derive(Default)]
struct ControlTable {
    active: HashMap<SessionRef, Weak<AsyncMutex<()>>>,
    walk: Weak<Mutex<HashSet<SessionRef>>>,
}

pub(super) struct ClosedWalk(Arc<Mutex<HashSet<SessionRef>>>);

pub(super) struct PendingReopens {
    pub(super) walk: ClosedWalk,
    pub(super) targets: BTreeMap<CentralSessionId, SessionRef>,
}

impl SessionControlLanes {
    fn lane(&self, target: &SessionRef) -> Arc<AsyncMutex<()>> {
        let mut table = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(lane) = table.active.get(target).and_then(Weak::upgrade) {
            return lane;
        }
        table.active.retain(|_, weak| weak.strong_count() != 0);
        let lane = Arc::new(AsyncMutex::new(()));
        table.active.insert(target.clone(), Arc::downgrade(&lane));
        lane
    }

    pub(super) async fn explicit(&self, target: &SessionRef) -> OwnedMutexGuard<()> {
        self.lane(target).lock_owned().await
    }

    pub(super) fn begin_walk(&self) -> ClosedWalk {
        let changed = Arc::default();
        self.0.lock().unwrap_or_else(PoisonError::into_inner).walk = Arc::downgrade(&changed);
        ClosedWalk(changed)
    }

    pub(super) fn committed(&self, target: &SessionRef) {
        let walk = self
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .walk
            .upgrade();
        if let Some(changed) = walk {
            changed
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(target.clone());
        }
    }

    pub(super) async fn recovery(
        &self,
        walk: &ClosedWalk,
        target: &SessionRef,
    ) -> Option<OwnedMutexGuard<()>> {
        let lease = self.lane(target).lock_owned().await;
        let changed = walk.0.lock().unwrap_or_else(PoisonError::into_inner);
        (!changed.contains(target)).then_some(lease)
    }
}
