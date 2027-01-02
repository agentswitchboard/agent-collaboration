//! Permission gating for Web live-sync topic subscriptions (`R2`).
use central_link_protocol::{LiveTopic, LiveTopicSet};
use fleet_signin::{
    FleetPermission,
    person_proof::{PersonClientType, PersonSocketAttachment},
};

pub fn granted_live_topics(
    connection: &PersonSocketAttachment,
    topics: Vec<LiveTopic>,
) -> LiveTopicSet {
    topics
        .into_iter()
        .filter(|topic| {
            connection.client_type() == PersonClientType::Web
                && match topic {
                    LiveTopic::Approvals => connection.client_type().allows_approval(),
                    LiveTopic::Machines | LiveTopic::Boards | LiveTopic::Inbox => {
                        connection.permits(FleetPermission::ViewOrganization)
                    }
                    LiveTopic::Workspaces => {
                        connection.permits(FleetPermission::ViewOrganization)
                            || connection.permits(FleetPermission::DiscoverWorkspaces)
                    }
                }
        })
        .collect()
}
