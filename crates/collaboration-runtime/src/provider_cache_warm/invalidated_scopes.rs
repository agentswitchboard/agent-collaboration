#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! The keep-warm scopes local mutations invalidated for one harness, so a
//! session that first resolves offline never warms on a fallback an owner
//! change has already overridden.
use super::{WarmChangeScope, WarmSessionScope};
use std::collections::HashSet;

/// Caps distinct tracked pre-cell invalidation scopes before conservatively widening to all scopes.
const MAX_TRACKED_INVALIDATED_SCOPES: usize = 256;

#[derive(Default)]
pub(super) struct InvalidatedScopes {
    all: bool,
    scopes: HashSet<WarmChangeScope>,
}

impl InvalidatedScopes {
    pub(super) fn record(&mut self, scope: WarmChangeScope) {
        if self.all {
            return;
        }
        if !self.scopes.contains(&scope) && self.scopes.len() >= MAX_TRACKED_INVALIDATED_SCOPES {
            self.all = true;
            self.scopes.clear();
            return;
        }
        self.scopes.insert(scope);
    }

    pub(super) fn matches(&self, scope: Option<&WarmSessionScope>) -> bool {
        if self.all {
            return true;
        }
        match scope {
            Some(known) => self.scopes.iter().any(|s| known.matches_scope(s)),
            // Scope is unknown (e.g. unregistered session or scope-less offline resolver):
            // conservatively suppress compiled fallback if any scope for this harness changed.
            None => !self.scopes.is_empty(),
        }
    }
}
