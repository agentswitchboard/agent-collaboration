//! The enrollment client has only its clock, identifier and approved external dependencies.

use std::collections::BTreeSet;

use super::{
    CargoMetadata, CargoPackage, DependencyKind, ManifestDependency,
    harness_stage_policy::CRATES_IO,
};

pub(super) const ENROLLMENT: &str = "switchboard-machine-enrollment";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum DependencySource {
    Workspace,
    CratesIo,
    Other,
}

pub(super) type PolicyResult = Result<(), Box<dyn std::error::Error>>;

fn allows(kind: DependencyKind, name: &str, source: DependencySource) -> bool {
    use DependencyKind::{Dev, Normal};
    use DependencySource::{CratesIo, Workspace};

    match (kind, source) {
        (Normal, Workspace) => matches!(
            name,
            "router-clock" | "state-machine-core" | "workspace-ids"
        ),
        // The provider owner and local TLS peers prove the client's post-quantum TLS.
        // The log capture proves what a failed refresh logs and that no token is in it.
        (Dev, Workspace) => matches!(
            name,
            "router-clock"
                | ENROLLMENT
                | "log-capture-test-support"
                | "outbound-tls-peer-test-support"
                | "switchboard-outbound-tls"
        ),
        (Normal, CratesIo) => matches!(
            name,
            "futures-util"
                | "httpdate"
                | "reqwest"
                | "rustls"
                | "serde"
                | "serde_json"
                | "thiserror"
                | "tokio"
                | "tracing"
                | "url"
                | "uuid"
                | "zeroize"
        ),
        (Dev, CratesIo) => matches!(name, "axum" | "chrono" | "hegeltest" | "tracing-subscriber"),
        _ => false,
    }
}

fn workspace_package(metadata: &CargoMetadata, package: &CargoPackage) -> bool {
    package.source.is_none() && metadata.workspace_members.contains(&package.id)
}

pub(super) fn enrollment(
    metadata: &CargoMetadata,
) -> Result<&CargoPackage, Box<dyn std::error::Error>> {
    metadata
        .packages
        .iter()
        .find(|package| package.name == ENROLLMENT && workspace_package(metadata, package))
        .ok_or_else(|| format!("BD1: missing workspace package {ENROLLMENT}").into())
}

fn feature_contract(kind: DependencyKind, name: &str) -> (bool, &'static [&'static str]) {
    use DependencyKind::{Dev, Normal};
    match (kind, name) {
        (Dev, ENROLLMENT | "router-clock") => (true, &["test-support"]),
        (Dev, "axum") => (false, &["http1", "tokio"]),
        (Dev, "hegeltest") => (true, &["static-engine"]),
        (Dev, "tracing-subscriber") => (true, &["env-filter", "fmt", "json"]),
        (Normal, "futures-util") => (false, &["sink", "std"]),
        (Normal, "reqwest") => (false, &["blocking", "rustls-tls-webpki-roots-no-provider"]),
        (Normal, "rustls") => (false, &["aws_lc_rs", "prefer-post-quantum", "std", "tls12"]),
        (Normal, "serde") => (true, &["derive"]),
        (Normal, "tokio") => (
            true,
            &[
                "io-util",
                "macros",
                "net",
                "process",
                "rt-multi-thread",
                "signal",
                "sync",
                "time",
            ],
        ),
        (Normal, "tracing") => (false, &["std"]),
        (Normal, "url") => (true, &["serde"]),
        (Normal, "uuid") => (true, &["v5", "v7"]),
        _ => (true, &[]),
    }
}

const DEBUG_HOSTS: &str = "codex-router-debug-hosts";
const PREVIEW_HOST: &str = "preview-host";

/// The preview launcher signs in over loopback HTTP, which only the enrollment fixture allows. Its
/// crate is never shipped, and only its one feature may reach the fixture: that feature names the
/// optional dependency and forwards exactly `test-support`. The authenticated provider launcher
/// needs only the dependency itself.
fn is_gated_preview_launcher(consumer: &CargoPackage, dependency: &ManifestDependency) -> bool {
    if consumer.name != DEBUG_HOSTS
        || dependency.rename.is_some()
        || !dependency.features.is_empty()
    {
        return false;
    }
    // Cargo accepts `dep:name` only for an optional dependency.
    let activation = format!("dep:{ENROLLMENT}");
    let fixture = format!("{ENROLLMENT}/test-support");
    let gate = consumer.package_features.get(PREVIEW_HOST);
    gate.is_some_and(|entries| entries.contains(&activation) && entries.contains(&fixture))
        && consumer.package_features.iter().all(|(name, entries)| {
            entries.iter().all(|entry| {
                let names_enrollment = entry == ENROLLMENT
                    || entry.strip_prefix("dep:") == Some(ENROLLMENT)
                    || entry
                        .split_once('/')
                        .is_some_and(|(alias, _)| alias.trim_end_matches('?') == ENROLLMENT);
                entry != PREVIEW_HOST
                    && (!names_enrollment
                        || (name == "local-central-debug-host" && entry == &activation)
                        || (name == PREVIEW_HOST && (entry == &activation || entry == &fixture)))
            })
        })
}

fn check_normal_consumers(metadata: &CargoMetadata, target: &CargoPackage) -> PolicyResult {
    for consumer in metadata
        .packages
        .iter()
        .filter(|package| workspace_package(metadata, package))
    {
        for dependency in &consumer.dependencies {
            if dependency.name != ENROLLMENT
                || dependency.kind == Some(DependencyKind::Dev)
                || dependency.path.as_deref() != target.manifest_path.parent()
            {
                continue;
            }
            let local_name = dependency.rename.as_deref().unwrap_or(ENROLLMENT);
            let forwarded = consumer.package_features.values().flatten().any(|feature| {
                feature
                    .split_once('/')
                    .is_some_and(|(alias, _)| alias.trim_end_matches('?') == local_name)
            });
            if (forwarded || !dependency.features.is_empty())
                && !is_gated_preview_launcher(consumer, dependency)
            {
                return Err(format!(
                    "BD1: {} enables an enrollment feature on a shipping dependency",
                    consumer.name
                )
                .into());
            }
        }
    }
    Ok(())
}

pub(super) fn check_declared(metadata: &CargoMetadata) -> PolicyResult {
    let package = enrollment(metadata)?;
    if package.package_features.len() != 1
        || !package
            .package_features
            .get("test-support")
            .is_some_and(Vec::is_empty)
    {
        return Err("BD1: enrollment declares unapproved feature definitions".into());
    }
    for dependency in &package.dependencies {
        let kind = dependency.kind.unwrap_or(DependencyKind::Normal);
        let source = match dependency.path.as_deref() {
            Some(path)
                if dependency.source.is_none()
                    && metadata.packages.iter().any(|candidate| {
                        candidate.name == dependency.name
                            && candidate.manifest_path.parent() == Some(path)
                            && workspace_package(metadata, candidate)
                    }) =>
            {
                DependencySource::Workspace
            }
            None if dependency.source.as_deref() == Some(CRATES_IO) => DependencySource::CratesIo,
            _ => DependencySource::Other,
        };
        if !allows(kind, &dependency.name, source) {
            return Err(format!(
                "BD1: forbidden declared {kind:?} dependency {ENROLLMENT} -> {} ({source:?})",
                dependency.name,
            )
            .into());
        }
        let (defaults, features) = feature_contract(kind, &dependency.name);
        let declared: BTreeSet<_> = dependency.features.iter().map(String::as_str).collect();
        let approved: BTreeSet<_> = features.iter().copied().collect();
        if dependency.uses_default_features != defaults || declared != approved {
            return Err(format!(
                "BD1: forbidden declared {kind:?} features {ENROLLMENT} -> {}: defaults={}, features={declared:?}",
                dependency.name, dependency.uses_default_features,
            ).into());
        }
    }
    check_normal_consumers(metadata, package)
}

pub(super) fn check_resolved(metadata: &CargoMetadata) -> PolicyResult {
    let package = enrollment(metadata)?;
    let node = metadata
        .resolve
        .nodes
        .iter()
        .find(|node| node.id == package.id)
        .ok_or_else(|| format!("BD1: missing resolved node for {ENROLLMENT}"))?;
    for dependency in &node.deps {
        let target = metadata
            .packages
            .iter()
            .find(|candidate| candidate.id == dependency.pkg)
            .ok_or_else(|| format!("BD1: dependency package {} is missing", dependency.pkg))?;
        let source = if workspace_package(metadata, target) {
            DependencySource::Workspace
        } else if !metadata.workspace_members.contains(&target.id)
            && target.source.as_deref() == Some(CRATES_IO)
        {
            DependencySource::CratesIo
        } else {
            DependencySource::Other
        };
        for edge in &dependency.dep_kinds {
            let kind = edge.kind.unwrap_or(DependencyKind::Normal);
            if !allows(kind, &target.name, source) {
                return Err(format!(
                    "BD1: forbidden resolved {kind:?} dependency {ENROLLMENT} -> {} ({source:?})",
                    target.name,
                )
                .into());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "enrollment_dependency_policy_test.rs"]
mod tests;
