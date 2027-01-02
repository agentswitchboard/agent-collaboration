//! One version per topic so a busy socket can observe both changes in one wake.
use central_link_protocol::{LiveTopic, LiveTopicSet};
use fleet_identity_protocol::OrganizationId;
use std::{
    collections::BTreeMap,
    sync::{Mutex, PoisonError},
};
use tokio::sync::watch;

pub(crate) type Versions = [u64; LiveTopic::ALL.len()];

#[derive(Default)]
pub(crate) struct LiveChangeWakes(Mutex<BTreeMap<OrganizationId, watch::Sender<Versions>>>);

impl LiveChangeWakes {
    pub(crate) fn sender(&self, organization: &OrganizationId) -> watch::Sender<Versions> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(organization.clone())
            .or_insert_with(|| watch::channel([0; LiveTopic::ALL.len()]).0)
            .clone()
    }
}

pub(crate) fn publish(sender: &watch::Sender<Versions>, topics: LiveTopicSet) {
    sender.send_modify(|versions| {
        for (topic, version) in LiveTopic::ALL.into_iter().zip(versions) {
            if topics.contains(topic) {
                *version += 1;
            }
        }
    });
}

pub(crate) fn unseen(
    subscribed: LiveTopicSet,
    seen: &mut Versions,
    current: Versions,
) -> Vec<LiveTopic> {
    let previous = std::mem::replace(seen, current);
    LiveTopic::ALL
        .into_iter()
        .zip(current.into_iter().zip(previous))
        .filter_map(|(topic, (version, last))| {
            (subscribed.contains(topic) && version > last).then_some(topic)
        })
        .collect()
}

#[cfg(test)]
#[path = "live_change_wakes_test.rs"]
mod tests;
