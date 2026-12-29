use super::{
    HostResult,
    launch_options::{LaunchMode, LaunchOptions, ProviderCommand},
};
use collaboration_central_conformance::{
    session_link_scenarios::SESSION_WORKSPACE, signin_fixtures,
};
use interactive_session_token_file::InteractiveSessionTokenFiles;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::Write,
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
};
pub(super) const PARENT: &str = "route-a-parent";
const CONTEXT: &str = "debug-host-context.json";
const ENROLLMENT: &str = "central-enrollment.json";
#[derive(Serialize, Deserialize, PartialEq, Eq, Clone)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Enrollment {
    pub organization_id: String,
    pub machine_id: workspace_ids::MachineId,
    pub enrollment_id: String,
    pub workspace_id: String,
    pub parent_session_id: String,
    pub parent_endpoint_id: String,
}
#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct HostContext {
    kind: String,
    run_directory: PathBuf,
    service_directory: PathBuf,
    workspace: PathBuf,
    router_root: PathBuf,
    proxy_root: Option<PathBuf>,
    port: Option<u16>,
    host_pid: u32,
    parent_session_id: String,
    parent_endpoint_id: String,
    session_bearer_token_path: PathBuf,
    workspace_id: String,
    machine_id: workspace_ids::MachineId,
    organization_id: String,
    claude_provider: Option<ProviderCommand>,
    cursor_provider: Option<ProviderCommand>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    antigravity_provider: Option<ProviderCommand>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    codex_executable: Option<PathBuf>,
}
impl HostContext {
    pub fn from_enrollment(options: &LaunchOptions, enrollment: &Enrollment) -> Self {
        let run = &options.run;
        let root = options.router_root();
        Self {
            kind: "debugHostPrepared".into(),
            run_directory: run.clone(),
            service_directory: run.join("agent-communication"),
            workspace: run.join("agent-workspace"),
            session_bearer_token_path: InteractiveSessionTokenFiles::new(&root).path_for(PARENT),
            router_root: root,
            proxy_root: options.proxy.as_ref().map(|proxy| proxy.root.clone()),
            port: options.proxy.as_ref().map(|proxy| proxy.port),
            host_pid: std::process::id(),
            parent_session_id: PARENT.into(),
            parent_endpoint_id: format!("{}-local", options.harness()),
            workspace_id: SESSION_WORKSPACE.into(),
            machine_id: enrollment.machine_id.clone(),
            organization_id: signin_fixtures::ORGANIZATION.into(),
            claude_provider: options.claude.clone(),
            cursor_provider: options.cursor.clone(),
            antigravity_provider: options.antigravity.clone(),
            codex_executable: options.codex_executable.clone(),
        }
    }
    pub fn publish(&self) -> HostResult<()> {
        write_record(&self.run_directory.join(CONTEXT), self, true)?;
        println!("{}", serde_json::to_string(self)?);
        Ok(())
    }
}
fn private_directory(path: &Path) -> HostResult<()> {
    let metadata = path.symlink_metadata()?;
    if !metadata.is_dir()
        || metadata.uid() != rustix::process::geteuid().as_raw()
        || metadata.mode() & 0o7777 != 0o700
        || path.canonicalize()? != path
    {
        return Err("expected canonical owner-private directory".into());
    }
    Ok(())
}
pub(super) fn private_file(path: &Path) -> HostResult<File> {
    let file = File::options()
        .read(true)
        .custom_flags(rustix::fs::OFlags::NOFOLLOW.bits().cast_signed())
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file()
        || meta.uid() != rustix::process::geteuid().as_raw()
        || meta.mode() & 0o7777 != 0o600
        || meta.nlink() != 1
        || path.canonicalize()? != path
    {
        return Err("invalid private file".into());
    }
    Ok(file)
}
fn write_record(path: &Path, record: &impl Serialize, replace: bool) -> HostResult<()> {
    let mut temp = tempfile::NamedTempFile::new_in(path.parent().ok_or("missing parent")?)?;
    serde_json::to_writer(&mut temp, record)?;
    temp.flush()?;
    temp.as_file().sync_all()?;
    if replace {
        temp.persist(path)?;
    } else {
        temp.persist_noclobber(path)?;
    }
    Ok(())
}
pub(super) fn prepare_directory(options: &LaunchOptions) -> HostResult<()> {
    for name in [
        "",
        "agent-communication",
        "router-root",
        "central-store",
        "central-store/modern",
        "router-root/secrets",
        "agent-workspace",
        "empty-codex-catalog",
        "peer-registry",
    ] {
        let path = options.run.join(name);
        if options.mode == LaunchMode::Fresh {
            fs::DirBuilder::new().mode(0o700).create(&path)?;
        }
        private_directory(&path)?;
    }
    if options.codex_executable.is_some() {
        for name in ["codex-home", "codex-schema"] {
            let path = options.run.join(name);
            if options.mode == LaunchMode::Fresh {
                fs::DirBuilder::new().mode(0o700).create(&path)?;
            }
            private_directory(&path)?;
        }
    }
    if options.antigravity.is_some() {
        let root = options.run.join("antigravity-root");
        if options.mode == LaunchMode::Fresh {
            fs::DirBuilder::new().mode(0o700).create(&root)?;
        }
        private_directory(&root)?;
    }
    if let Some(admit_directory) = &options.admit_directory {
        let relative = admit_directory
            .strip_prefix(&options.run)
            .map_err(|_| "admit directory must stay inside the run directory")?;
        let mut current = options.run.clone();
        for component in relative.components() {
            current.push(component);
            if options.mode == LaunchMode::Fresh || !current.try_exists()? {
                fs::DirBuilder::new().mode(0o700).create(&current)?;
            }
            private_directory(&current)?;
        }
    }
    Ok(())
}
pub(super) fn save_enrollment(options: &LaunchOptions, enrollment: &Enrollment) -> HostResult<()> {
    write_record(&options.run.join(ENROLLMENT), enrollment, false)
}
pub(super) fn read_enrollment(options: &LaunchOptions) -> HostResult<Enrollment> {
    let run = &options.run;
    let enrollment: Enrollment = serde_json::from_reader(private_file(&run.join(ENROLLMENT))?)?;
    let previous: HostContext = serde_json::from_reader(private_file(&run.join(CONTEXT))?)?;
    let mut expected = HostContext::from_enrollment(options, &enrollment);
    expected.host_pid = previous.host_pid;
    if previous != expected
        || enrollment.parent_session_id != PARENT
        || enrollment.parent_endpoint_id != expected.parent_endpoint_id
        || enrollment.organization_id != expected.organization_id
        || enrollment.workspace_id != SESSION_WORKSPACE
        || run.join("agent-communication/service.json").try_exists()?
    {
        return Err("resume requires matching stopped Host".into());
    }
    private_directory(&run.join("router-root/mcp-tokens"))?;
    if !options
        .router_root()
        .join("credentials.sqlite")
        .symlink_metadata()?
        .is_file()
    {
        return Err("missing credential store".into());
    }
    Ok(enrollment)
}
