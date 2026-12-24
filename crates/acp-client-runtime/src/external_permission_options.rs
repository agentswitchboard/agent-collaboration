//! Decode ACP option kinds into ordered, exact-ID approval choices.

use std::collections::BTreeSet;

use agent_client_protocol::schema::v1::{PermissionOption, PermissionOptionKind};
use session_event_model::{
    ApprovalChoice, ApprovalEffect, ApprovalScope, OfferedOption, OfferedOptionId, OfferedOptions,
};

use crate::ProviderPersistenceTarget;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RefusedPermissionOption {
    pub option_id: String,
    pub label: String,
    pub provider_kind: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RefusedPermissionOptions {
    pub reason: &'static str,
    pub options: Vec<RefusedPermissionOption>,
}

pub(crate) fn map_permission_options(
    options: Vec<PermissionOption>,
    persistent_target: ProviderPersistenceTarget,
) -> Result<OfferedOptions, RefusedPermissionOptions> {
    let original_options = options
        .iter()
        .map(|option| RefusedPermissionOption {
            option_id: option.option_id.0.to_string(),
            label: bounded_option_label(&option.name),
            provider_kind: format!("{:?}", option.kind),
        })
        .collect::<Vec<_>>();
    let refusal = |reason| RefusedPermissionOptions {
        reason,
        options: original_options.clone(),
    };
    if options.is_empty() {
        return Err(refusal("permission options are empty"));
    }

    let mut identifiers = BTreeSet::new();
    let mut mapped = Vec::with_capacity(options.len());
    for option in options {
        let option_id = option.option_id.0.to_string();
        if option_id.is_empty() {
            return Err(refusal("permission option identifier is empty"));
        }
        if !identifiers.insert(option_id.clone()) {
            return Err(refusal("permission options contain a duplicate identifier"));
        }
        let choice = match option.kind {
            PermissionOptionKind::AllowOnce => {
                ApprovalChoice::new(ApprovalEffect::Allow, ApprovalScope::Once)
            }
            PermissionOptionKind::RejectOnce => {
                ApprovalChoice::new(ApprovalEffect::Decline, ApprovalScope::Once)
            }
            PermissionOptionKind::AllowAlways => ApprovalChoice::new(
                ApprovalEffect::Allow,
                ApprovalScope::persistent(persistent_target.disclosure())
                    .map_err(|_| refusal("persistent permission destination is unavailable"))?,
            ),
            PermissionOptionKind::RejectAlways => ApprovalChoice::new(
                ApprovalEffect::Decline,
                ApprovalScope::persistent(persistent_target.disclosure())
                    .map_err(|_| refusal("persistent permission destination is unavailable"))?,
            ),
            _ => return Err(refusal("permission option kind is unrecognized")),
        };
        let option_id = OfferedOptionId::new(option_id)
            .map_err(|_| refusal("permission option identifier is empty"))?;
        mapped.push(OfferedOption {
            option_id,
            label: bounded_option_label(&option.name),
            choice,
        });
    }
    OfferedOptions::new(mapped)
        .map_err(|_| refusal("permission options are empty or contain duplicate identifiers"))
}

fn bounded_option_label(label: &str) -> String {
    label.chars().take(120).collect()
}

#[cfg(test)]
#[path = "external_permission_options_test.rs"]
mod tests;
