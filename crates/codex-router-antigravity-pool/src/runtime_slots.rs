//! Serialize replacement per profile. A dispatch holds a shared auth lease
//! throughout use, so revision changes cannot race an in-flight RPC.
use super::{PoolError, lock};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};
use uuid::Uuid;

struct ProfileSlot<T> {
    runtime: Mutex<(i64, Arc<T>)>,
    lifecycle: tokio::sync::Mutex<()>,
}
pub struct RuntimeSlots<T> {
    slots: Mutex<HashMap<Uuid, Arc<ProfileSlot<T>>>>,
}
impl<T> Default for RuntimeSlots<T> {
    fn default() -> Self {
        Self {
            slots: Mutex::default(),
        }
    }
}
impl<T> RuntimeSlots<T> {
    pub fn install(&self, id: Uuid, revision: i64, runtime: Arc<T>) {
        lock(&self.slots).insert(
            id,
            Arc::new(ProfileSlot {
                runtime: Mutex::new((revision, runtime)),
                lifecycle: tokio::sync::Mutex::new(()),
            }),
        );
    }
    pub fn get(&self, id: Uuid) -> Option<Arc<T>> {
        Some(lock(&lock(&self.slots).get(&id)?.runtime).1.clone())
    }
    pub fn all(&self) -> Vec<Arc<T>> {
        lock(&self.slots)
            .values()
            .map(|slot| lock(&slot.runtime).1.clone())
            .collect()
    }
    pub async fn for_revision<F: Future<Output = Result<Arc<T>, PoolError>>>(
        &self,
        id: Uuid,
        revision: i64,
        replace: impl FnOnce(Arc<T>) -> F,
    ) -> Result<Arc<T>, PoolError> {
        let slot = lock(&self.slots)
            .get(&id)
            .cloned()
            .ok_or(PoolError::Unavailable)?;
        let _guard = slot.lifecycle.lock().await;
        let (current, runtime) = lock(&slot.runtime).clone();
        match current.cmp(&revision) {
            std::cmp::Ordering::Greater => Err(PoolError::Unavailable),
            std::cmp::Ordering::Equal => Ok(runtime),
            std::cmp::Ordering::Less => {
                let next = replace(runtime).await?;
                *lock(&slot.runtime) = (revision, next.clone());
                Ok(next)
            }
        }
    }
}
