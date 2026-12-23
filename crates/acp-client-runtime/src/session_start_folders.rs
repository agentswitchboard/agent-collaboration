//! Native provider directories and metadata shared by create, load and resume.

use agent_client_protocol::schema::v1::Meta;
use std::path::{Path, PathBuf};

pub(crate) struct SessionStartFolders {
    /// The scratch folder, then the work roots that exist; empty for an agent
    /// that doesn't accept additional directories.
    pub(crate) additional_directories: Vec<PathBuf>,
    pub(crate) meta: Option<Meta>,
}

pub(crate) fn session_start_folders(
    scratch_folder: Option<&Path>,
    work_roots: &crate::SessionWorkRoots,
    behavior: &dyn crate::ProviderBehavior,
    supports_additional_directories: bool,
) -> SessionStartFolders {
    let folders = session_folders(scratch_folder, &work_roots.roots);
    let meta = behavior.session_new_meta(&crate::SessionWorkRoots {
        roots: folders.clone(),
        router_auto: work_roots.router_auto,
    });
    SessionStartFolders {
        additional_directories: if supports_additional_directories {
            folders
        } else {
            Vec::new()
        },
        meta,
    }
}

/// A session's folders beyond its working folder, as an agent is told them:
/// the scratch folder, then the work roots that exist, once each.
fn session_folders(scratch_folder: Option<&Path>, work_roots: &[PathBuf]) -> Vec<PathBuf> {
    let mut folders: Vec<PathBuf> = scratch_folder.map(Path::to_path_buf).into_iter().collect();
    for root in work_roots {
        if root.is_dir() && !folders.contains(root) {
            folders.push(root.clone());
        }
    }
    folders
}
