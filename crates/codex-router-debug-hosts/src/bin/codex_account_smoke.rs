#![deny(clippy::wildcard_enum_match_arm)]
#[path = "codex_account_smoke/invariants.rs"]
mod invariants;
#[cfg(test)]
#[path = "codex_account_smoke_test.rs"]
mod tests;

use clap::Parser;
use codex_account_adapter::{
    AppServerLifecycleOwner, CodexAccountAdapter, CodexHomeManager, CodexRpcTransport,
    CodexTransportConnector, ProfileHomeSpec, UnixSocketCodexConnector, wire,
};
use invariants::{Snapshot, isolated_root};
use router_clock::{RuntimeClock, SystemRuntimeClock, timeout};
use serde_json::{Value, json};
use std::{
    io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfile, AccountProfileId, AccountProfileStorePort,
    EpochBoundAppServerLiveness, HarnessAccountAdapter, HarnessAuthMethod, LaunchMode,
    ProfileAdminStatus, ProfileLabel,
};
use switchboard_account_store::{AccountStore, HARNESS_ACCOUNTS_DATABASE};
use vendor_protocol::codex::GetAccountResponse;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
#[derive(Parser)]
struct Args {
    #[arg(long)]
    state_root: PathBuf,
    #[arg(long)]
    codex_executable: Option<PathBuf>,
    #[arg(long)]
    codex_home: Option<PathBuf>,
    #[arg(long)]
    json: bool,
}

#[tokio::main]
async fn main() -> Result<()> {
    switchboard_outbound_tls::install_post_quantum_tls_provider()?;
    let clock = Arc::new(SystemRuntimeClock::new());
    let args = Args::parse();
    let home = PathBuf::from(std::env::var_os("HOME").ok_or("HOME missing")?);
    let codex_home = args.codex_home.unwrap_or_else(|| home.join(".codex"));
    let root = isolated_root(&args.state_root, &home, &codex_home)?;
    let executable = args.codex_executable.unwrap_or_else(|| {
        let managed = codex_native_integration::CodexPaths::from_codex_home(codex_home.clone())
            .managed_executable();
        if managed.is_file() {
            managed
        } else {
            "codex".into()
        }
    });
    let before = Snapshot::capture(&codex_home)?;
    let result = probe(&root, &codex_home, executable, clock).await;
    let count = before.verify(&Snapshot::capture(&codex_home)?)?;
    let mut receipt = result?;
    receipt
        .as_object_mut()
        .ok_or("malformed receipt")?
        .insert("router_processes_preserved".into(), json!(count));
    receipt
        .as_object_mut()
        .ok_or("malformed receipt")?
        .insert("auth_unchanged".into(), json!(true));
    if args.json {
        println!("{receipt}")
    } else {
        println!(
            "Codex account smoke passed\n{}",
            serde_json::to_string_pretty(&receipt)?
        )
    }
    Ok(())
}

fn native_config(config: &Value) -> io::Result<()> {
    let settings = config
        .get("config")
        .and_then(Value::as_object)
        .ok_or_else(|| io::Error::other("missing configuration"))?;
    let provider = settings
        .get("model_provider")
        .or_else(|| settings.get("modelProvider"));
    // Project trust paths and MCP names can legitimately contain "codex-router".
    // Inspect the active provider and routing configuration only.
    let routed = [
        "model_providers",
        "modelProviders",
        "openai_base_url",
        "openaiBaseUrl",
        "chatgpt_base_url",
        "chatgptBaseUrl",
        "base_url",
        "baseUrl",
    ]
    .into_iter()
    .filter_map(|key| settings.get(key))
    .any(|value| {
        let text = value.to_string();
        text.contains("codex-router") || text.contains("127.0.0.1:19741")
    });
    if routed || provider.is_some_and(|p| !p.is_null() && p != "openai") {
        return Err(io::Error::other("non-native provider configuration"));
    }
    Ok(())
}

fn profile(clock: &dyn RuntimeClock) -> Result<AccountProfile> {
    let now = clock.utc_now().timestamp_millis();
    let mint = || -> Result<AccountProfileId> {
        let mut bytes = [0; 10];
        getrandom::fill(&mut bytes).map_err(|_| "entropy unavailable")?;
        Ok(AccountProfileId::new_v7(now.unsigned_abs(), bytes))
    };
    Ok(AccountProfile {
        profile_id: mint()?,
        label: ProfileLabel::try_from("smoke-codex".to_owned())?,
        harness: AccountHarnessKind::Codex,
        owner_person_id: String::from(mint()?).parse()?,
        auth_method: HarnessAuthMethod::OAuth,
        local_principal_digest: None,
        admin_status: ProfileAdminStatus::Enabled,
        principal_slot_id: None,
        credit_usage_policy: switchboard_account_contracts::CreditUsagePolicy::Disallow,
        weekly_quota_floor_bps: None,
        created_at_ms: now,
        updated_at_ms: now,
    })
}

async fn connect(
    clock: Arc<dyn RuntimeClock>,
    home: &ProfileHomeSpec,
) -> Result<impl CodexRpcTransport> {
    let connector = UnixSocketCodexConnector::new(clock.clone(), Duration::from_secs(5));
    timeout(clock.as_ref(), Duration::from_secs(20), async {
        loop {
            if let Ok(transport) = connector.connect(home).await {
                return transport;
            }
            clock.sleep_for(Duration::from_millis(50)).await;
        }
    })
    .await
    .map_err(|_| "Codex initialization timed out".into())
}

async fn read_native(transport: &mut impl CodexRpcTransport) -> Result<Value> {
    let config = transport
        .request("config/read", json!({"includeLayers":false}))
        .await?;
    native_config(&config)?;
    let raw = transport
        .request(
            "account/read",
            serde_json::to_value(wire::encode_account_read_params(false))?,
        )
        .await?;
    let account: GetAccountResponse =
        serde_json::from_value(raw).map_err(|_| "account/read schema mismatch")?;
    Ok(
        json!({"native_openai":true,"requires_openai_auth":account.requires_openai_auth,"account_present":account.account.flatten().is_some()}),
    )
}

async fn probe(
    root: &Path,
    default_home: &Path,
    executable: PathBuf,
    clock: Arc<dyn RuntimeClock>,
) -> Result<Value> {
    let path = root.join(HARNESS_ACCOUNTS_DATABASE);
    let store = AccountStore::open(&path).await?;
    let account = profile(clock.as_ref())?;
    store.save_profile(&account).await?;
    if path.metadata()?.mode() & 0o7777 != 0o600
        || store.load_profile(account.profile_id).await?.as_ref() != Some(&account)
    {
        return Err("unsafe profile store".into());
    }
    let homes = CodexHomeManager::for_router_root(root, default_home.to_owned())?;
    let home = homes.prepare_profile_home(&account)?;
    if home.root_dir.metadata()?.mode() & 0o7777 != 0o700
        || home.root_dir == default_home
        || home.socket_path.as_os_str().len() > 103
    {
        return Err("profile isolation failed".into());
    }
    let adapter = CodexAccountAdapter::new(
        homes,
        UnixSocketCodexConnector::new(clock.clone(), Duration::from_secs(5)),
        clock.clone(),
        executable,
        false,
        Duration::from_secs(900),
    );
    let mut lifecycle = AppServerLifecycleOwner::new(clock.clone(), Duration::from_secs(1));
    let id = account.profile_id;
    let epoch = lifecycle.start_door(&home)?;
    let spec = adapter
        .launch_spec(
            &account,
            &account.owner_person_id,
            epoch,
            LaunchMode::Create,
        )
        .await?;
    if spec.arguments.iter().any(|arg| {
        let text = arg.to_string_lossy();
        !text.starts_with("unix://")
            && (text.contains("codex-router") || text.contains("127.0.0.1:19741"))
    }) || spec.environment.iter().any(|(name, _)| {
        matches!(
            name.to_str(),
            Some(
                "OPENAI_BASE_URL"
                    | "OPENAI_API_KEY"
                    | "CODEX_API_KEY"
                    | "CODEX_ACCESS_TOKEN"
                    | "CODEX_AUTHAPI_BASE_URL"
                    | "CODEX_SQLITE_HOME"
                    | "CODEX_ROUTER_TOKEN"
            )
        )
    }) {
        return Err("conflicting Codex launch configuration".into());
    }
    if !spec
        .environment
        .iter()
        .any(|(name, value)| name == "CODEX_HOME" && value == home.root_dir.as_os_str())
    {
        return Err("missing isolated Codex home".into());
    }
    let mut child = tokio::process::Command::new(&spec.executable)
        .args(&spec.arguments)
        .env_clear()
        .envs(spec.environment)
        .current_dir(root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()?;
    let mut handle = None;
    let result = async {
        let mut transport = connect(clock, &home).await?;
        let live = handle.insert(lifecycle.mark_ready(id, epoch)?);
        if !live.is_alive() {
            return Err("door never became live".into());
        }
        read_native(&mut transport).await
    }
    .await;
    let killed = child.start_kill();
    child.wait().await?;
    killed?;
    let mut receipt = result?;
    lifecycle.on_door_crashed(id, epoch)?;
    if handle.is_none_or(|live| live.is_alive()) {
        return Err("door remained live".into());
    }
    receipt
        .as_object_mut()
        .ok_or("malformed receipt")?
        .insert("epoch_revoked".into(), json!(true));
    receipt
        .as_object_mut()
        .ok_or("malformed receipt")?
        .insert("database_mode".into(), json!("0600"));
    receipt
        .as_object_mut()
        .ok_or("malformed receipt")?
        .insert("home_mode".into(), json!("0700"));
    receipt
        .as_object_mut()
        .ok_or("malformed receipt")?
        .insert("isolated_home".into(), json!(true));
    Ok(receipt)
}
