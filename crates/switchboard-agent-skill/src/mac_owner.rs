//! Whose homes a build may change.
use crate::AgentProgram;
use std::path::Path;

/// The person's own programs are for the installed Router alone.
#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error(
    "this is not the installed Router of this Mac, so it does not change the programs of this Mac's user"
)]
pub struct NotThisMacsUser;

/// Whether this build may change the skills in `home`. In the home of this Mac's user only a
/// release build with that user's own Router folder may, and nowhere may a link lead another
/// build there. The Router's folder holds the person's switch, so the same goes for it. In any
/// other home, as a test has it, there is nobody's work to protect.
///
/// # Errors
/// It may not.
pub fn may_change(home: &Path, router_root: &Path) -> Result<(), NotThisMacsUser> {
    let user = nix::unistd::User::from_uid(nix::unistd::getuid());
    let owner = user.ok().flatten().ok_or(NotThisMacsUser)?.dir;
    let is_installed = !cfg!(debug_assertions)
        && is_same(home, &owner)
        && is_same(router_root, &owner.join(".codex-router"));
    let leads_to_owner = is_same(home, &owner)
        || lies_in(router_root, &owner)
        || AgentProgram::ALL
            .into_iter()
            .any(|program| lies_in(&program.skills_folder(home), &owner));
    if is_installed || !leads_to_owner {
        Ok(())
    } else {
        Err(NotThisMacsUser)
    }
}

fn is_same(one: &Path, other: &Path) -> bool {
    one == other
        || one
            .canonicalize()
            .is_ok_and(|one| other.canonicalize().is_ok_and(|other| one == other))
}

/// Whether `path` is below `folder`, also through a link, and also when it is not there yet. A
/// path of which nothing can be found counts as being there.
fn lies_in(path: &Path, folder: &Path) -> bool {
    let Ok(folder) = folder.canonicalize() else {
        return true;
    };
    path.ancestors()
        .find_map(|there| there.canonicalize().ok())
        .is_none_or(|there| there.starts_with(folder))
}

#[cfg(test)]
#[path = "mac_owner_test.rs"]
mod tests;
