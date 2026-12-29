//! Topic names shared by Web subscriptions, socket attachments and committed changes.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum LiveTopic {
    Approvals,
    Machines,
}

impl LiveTopic {
    pub const ALL: [Self; 2] = [Self::Approvals, Self::Machines];
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(from = "Vec<LiveTopic>", into = "Vec<LiveTopic>")]
pub struct LiveTopicSet([bool; 2]);

// A sleeping socket keeps topic names even when a newer Worker adds topics.
impl From<Vec<LiveTopic>> for LiveTopicSet {
    fn from(topics: Vec<LiveTopic>) -> Self {
        topics.into_iter().collect()
    }
}

impl From<LiveTopicSet> for Vec<LiveTopic> {
    fn from(set: LiveTopicSet) -> Self {
        set.topics()
    }
}

impl LiveTopicSet {
    pub fn insert(&mut self, topic: LiveTopic) {
        match topic {
            LiveTopic::Approvals => self.0[0] = true,
            LiveTopic::Machines => self.0[1] = true,
        }
    }

    pub fn contains(self, topic: LiveTopic) -> bool {
        match topic {
            LiveTopic::Approvals => self.0[0],
            LiveTopic::Machines => self.0[1],
        }
    }

    pub fn is_empty(self) -> bool {
        self == Self::default()
    }

    pub fn topics(self) -> Vec<LiveTopic> {
        LiveTopic::ALL
            .into_iter()
            .filter(|topic| self.contains(*topic))
            .collect()
    }
}

impl FromIterator<LiveTopic> for LiveTopicSet {
    fn from_iter<I: IntoIterator<Item = LiveTopic>>(topics: I) -> Self {
        let mut set = Self::default();
        for topic in topics {
            set.insert(topic);
        }
        set
    }
}
