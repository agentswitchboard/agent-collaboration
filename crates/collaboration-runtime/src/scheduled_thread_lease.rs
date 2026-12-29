//! A single native turn owner across scheduled and remote submissions.
use super::{BTreeSet, Mutex, Refusal};
pub(super) struct ScheduledThreadLease<'a> {
    active: &'a Mutex<BTreeSet<String>>,
    id: &'a str,
}

impl<'a> ScheduledThreadLease<'a> {
    pub(super) fn try_acquire(
        active: &'a Mutex<BTreeSet<String>>,
        id: &'a str,
    ) -> Result<Self, Refusal> {
        if !active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(id.to_owned())
        {
            return Err(Refusal::SessionBusy);
        }
        Ok(Self { active, id })
    }
}

impl Drop for ScheduledThreadLease<'_> {
    fn drop(&mut self) {
        self.active
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(self.id);
    }
}
