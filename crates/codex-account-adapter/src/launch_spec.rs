use crate::{CodexAdapterError as Error, ProfileHomeSpec};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};
use switchboard_account_contracts::{
    CommercialCredentialDelivery as Delivery, LeaseId, validate_commercial_lease_delivery,
};
use switchboard_account_contracts::{DoorEpoch, LaunchMode};
use zeroize::Zeroizing;

#[derive(Clone, PartialEq, Eq)]
struct LeaseBinding {
    id: LeaseId,
    expires_at_ms: i64,
    entries: Zeroizing<Vec<(String, String)>>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct CodexLaunchSpec {
    lease: Option<LeaseBinding>,
    pub read_only_skill_roots: Vec<PathBuf>,
    bound_skill_roots: Vec<PathBuf>,
    pub executable: PathBuf,
    pub codex_home: PathBuf,
    pub socket_path: PathBuf,
    pub arguments: Vec<OsString>,
    pub environment: Vec<(OsString, OsString)>,
    pub door_epoch: DoorEpoch,
    pub mode: LaunchMode,
}

pub fn build_launch_spec(
    executable: &Path,
    home: &ProfileHomeSpec,
    door_epoch: DoorEpoch,
    mode: LaunchMode,
    remote_control: bool,
) -> CodexLaunchSpec {
    let mut arguments: Vec<OsString> = Vec::new();
    for setting in codex_native_integration::router_permission_profile_overrides() {
        arguments.extend(["-c".into(), setting.into()]);
    }
    arguments.push("app-server".into());
    let mut environment = vec![("CODEX_HOME".into(), home.root_dir.clone().into_os_string())];
    if remote_control {
        arguments.push("--remote-control".into());
    } else {
        environment.push((
            "CODEX_INTERNAL_APP_SERVER_REMOTE_CONTROL_DISABLED".into(),
            "1".into(),
        ));
    }
    let mut endpoint = OsString::from("unix://");
    endpoint.push(&home.socket_path);
    arguments.extend(["--listen".into(), endpoint]);
    let roots = match home.kind {
        switchboard_account_contracts::ProfileHomeKind::ManagedIsolated => vec![home.skills_root()],
        switchboard_account_contracts::ProfileHomeKind::DefaultHome => Vec::new(),
    };
    CodexLaunchSpec {
        read_only_skill_roots: roots.clone(),
        bound_skill_roots: roots,
        lease: None,
        executable: executable.to_owned(),
        codex_home: home.root_dir.clone(),
        socket_path: home.socket_path.clone(),
        arguments,
        environment,
        door_epoch,
        mode,
    }
}

impl std::fmt::Debug for CodexLaunchSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CodexLaunchSpec")
            .field("door_epoch", &self.door_epoch)
            .field("mode", &self.mode)
            .field("environment", &"[redacted]")
            .finish_non_exhaustive()
    }
}

impl CodexLaunchSpec {
    // ProfileHomeSpec is also constructed by the CLI and carries no ambient home.
    // Bind the manager's validated list before the spec leaves the adapter.
    pub(crate) fn bind_skill_roots(&mut self, roots: Vec<PathBuf>) {
        self.read_only_skill_roots = roots.clone();
        self.bound_skill_roots = roots;
    }

    pub(crate) fn apply_lease(
        &mut self,
        id: LeaseId,
        delivery: Delivery,
        expires_at_ms: i64,
        now_ms: i64,
    ) -> Result<(), Error> {
        if now_ms >= expires_at_ms {
            return Err(Error::CommercialLeaseExpired);
        }
        validate_commercial_lease_delivery(&delivery)
            .map_err(|_| Error::InvalidCommercialDelivery)?;
        let entries = match delivery {
            Delivery::GatewayBearerLease {
                endpoint_url,
                bearer_token,
                ..
            } => Zeroizing::new(vec![
                ("OPENAI_BASE_URL".into(), endpoint_url),
                ("OPENAI_API_KEY".into(), bearer_token.to_string()),
            ]),
            Delivery::DirectApiKeyLease { env_vars } => {
                if !matches!(env_vars.as_slice(),[(name,_)] if name=="OPENAI_API_KEY") {
                    return Err(Error::InvalidCommercialDelivery);
                }
                env_vars
            }
            Delivery::ShortLivedCloudStsLease { env_vars, .. } => {
                if !env_vars.iter().all(|(name, _)| {
                    matches!(
                        name.as_str(),
                        "AWS_ACCESS_KEY_ID"
                            | "AWS_SECRET_ACCESS_KEY"
                            | "AWS_SESSION_TOKEN"
                            | "AWS_REGION"
                            | "AWS_DEFAULT_REGION"
                    )
                }) {
                    return Err(Error::InvalidCommercialDelivery);
                }
                env_vars
            }
        };
        self.environment
            .extend(entries.iter().map(|(k, v)| (k.into(), v.into())));
        self.lease = Some(LeaseBinding {
            id,
            expires_at_ms,
            entries,
        });
        Ok(())
    }

    pub(crate) fn check_lease(&self, now_ms: i64) -> Result<(), Error> {
        if self
            .lease
            .as_ref()
            .is_some_and(|lease| now_ms >= lease.expires_at_ms)
        {
            return Err(Error::CommercialLeaseExpired);
        }
        Ok(())
    }

    // The supervisor consumes argv and environment. Checking only the metadata
    // would let a sibling's CODEX_HOME survive an otherwise correct restore.
    pub(crate) fn matches_home_spec(&self, expected: &ProfileHomeSpec) -> bool {
        let remote_control = self.arguments.iter().any(|arg| arg == "--remote-control");
        let mut base = build_launch_spec(
            &self.executable,
            expected,
            self.door_epoch,
            self.mode.clone(),
            remote_control,
        );
        if let Some(lease) = &self.lease {
            base.environment
                .extend(lease.entries.iter().map(|(k, v)| (k.into(), v.into())));
        }
        self.codex_home == expected.root_dir
            && self.read_only_skill_roots == self.bound_skill_roots
            && self.socket_path == expected.socket_path
            && self.arguments == base.arguments
            && self.environment == base.environment
    }
}
