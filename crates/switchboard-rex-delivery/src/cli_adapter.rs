//! Unix-only Rex transport. No PATH resolution, server autostart or terminal output diagnostics.
use crate::{
    composer_probe::probe_composer,
    domain::{
        ComposerState, Foreground, ReadyInputLine, RexInstanceId, RexInteractiveHarness,
        RexNudgeKind, RexServerUri, RexSessionId, RexUnavailableReason as Error, VerifiedRexTarget,
    },
    ports::{RexDeliveryPort, RexResult, RexSessionClient, TerminalState},
    styled_screen::MAX_SCREEN_BYTES,
};
use router_clock::{RuntimeClock, timeout};
use rustix::process::geteuid;
use serde_json::{Value, json};
use std::{
    os::unix::fs::{FileTypeExt, MetadataExt},
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};

const APP: &str = "/Applications/Rex.app/Contents/Helpers/Rex Server.rex/Contents/MacOS/rex";
const USER_APP: &str = "Library/Application Support/com.superlogical.rex/RexServer/Versions/Current/Rex Server.app/Contents/MacOS/rex";
/// The first Rex whose blocks have the `input` method, which types a paste and Enter in one step.
const OLDEST_API_REVISION: u64 = 41;
/// How the Rex program ends when the pane or the session it was asked for does not exist.
const NOT_FOUND_EXIT: i32 = 3;
/// Cursor draws a paste within a few of these looks.
const LOOKS_FOR_TYPED_LINE: u32 = 20;
const LOOK_INTERVAL: Duration = Duration::from_millis(50);
fn allowed_directory(path: &Path, mode: u32, uid: u32, bundle: bool) -> bool {
    mode & 0o002 == 0
        && (mode & 0o020 == 0 || (bundle && uid == 0 && path == Path::new("/Applications")))
}
fn trusted_binary(path: &Path, owner: u32) -> bool {
    let bundle = path == Path::new(APP);
    if !path.is_absolute()
        || path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return false;
    }
    let Ok(file) = path.symlink_metadata() else {
        return false;
    };
    file.is_file()
        && file.mode() & 0o122 == 0o100
        && (file.uid() == owner || (bundle && file.uid() == 0))
        && path.ancestors().skip(1).all(|dir| {
            dir.symlink_metadata().is_ok_and(|m| {
                m.is_dir()
                    && (m.uid() == 0 || m.uid() == owner)
                    && allowed_directory(dir, m.mode(), m.uid(), bundle)
            })
        })
}
fn private_socket(path: &Path, owner: u32) -> bool {
    path.symlink_metadata()
        .is_ok_and(|m| m.file_type().is_socket() && m.uid() == owner && m.mode() & 0o777 == 0o600)
        && path.parent().is_some_and(|parent| {
            parent
                .symlink_metadata()
                .is_ok_and(|m| m.is_dir() && m.uid() == owner && m.mode() & 0o777 == 0o700)
                && parent
                    .ancestors()
                    .all(|dir| dir.symlink_metadata().is_ok_and(|m| m.is_dir()))
        })
}
pub struct CliRexDeliveryAdapter {
    clock: Arc<dyn RuntimeClock>,
    paths: Vec<PathBuf>,
}
impl CliRexDeliveryAdapter {
    pub fn new(
        clock: Arc<dyn RuntimeClock>,
        binary: Option<PathBuf>,
        home: Option<PathBuf>,
    ) -> Self {
        let paths = match binary {
            Some(path) => vec![path],
            None => home
                .map(|dir| dir.join(USER_APP))
                .into_iter()
                .chain([PathBuf::from(APP)])
                .collect(),
        };
        Self { clock, paths }
    }
    async fn invoke(&self, target: &VerifiedRexTarget, args: &[&str]) -> Result<Value, Error> {
        let uid = geteuid().as_raw();
        let binary = self
            .paths
            .iter()
            .find(|p| trusted_binary(p, uid))
            .ok_or(Error::RexBinaryMissing)?;
        if !private_socket(&target.server.path, uid) {
            return Err(Error::InvalidSocketPermissions);
        }
        let output = timeout(
            self.clock.as_ref(),
            Duration::from_secs(3),
            tokio::process::Command::new(binary)
                .args(["--autostart=false", "-S", &target.server.uri])
                .args(args)
                .env_clear()
                .stdin(Stdio::null())
                .kill_on_drop(true)
                .output(),
        )
        .await
        .map_err(|_| Error::Timeout)?
        .map_err(|_| Error::ServerUnreachable)?;
        if !output.status.success() {
            return Err(match output.status.code() {
                Some(NOT_FOUND_EXIT) => Error::BlockClosed,
                _ if String::from_utf8_lossy(&output.stderr).contains("server is not running") => {
                    Error::ServerUnreachable
                }
                _ => Error::ProtocolError("error reply"),
            });
        }
        serde_json::from_slice(&output.stdout).map_err(|_| Error::ProtocolError("reply"))
    }
    async fn call(
        &self,
        t: &VerifiedRexTarget,
        method: &str,
        payload: Value,
    ) -> Result<Value, Error> {
        self.invoke(
            t,
            &[
                "block",
                "call",
                "-b",
                t.block().as_str(),
                method,
                &payload.to_string(),
            ],
        )
        .await
    }
    async fn api(
        &self,
        t: &VerifiedRexTarget,
        method: &str,
        sid: &RexSessionId,
    ) -> Result<Value, Error> {
        self.invoke(
            t,
            &[
                "api",
                "call",
                method,
                &json!({"session_id":sid.0}).to_string(),
            ],
        )
        .await
    }
}
type Field = &'static str;
fn field(value: &Value, key: Field) -> Result<&Value, Error> {
    value.get(key).ok_or(Error::ProtocolError(key))
}
fn string(value: &Value, key: Field) -> Result<&str, Error> {
    field(value, key)?
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or(Error::ProtocolError(key))
}
fn boolean(value: &Value, key: Field) -> Result<bool, Error> {
    field(value, key)?
        .as_bool()
        .ok_or(Error::ProtocolError(key))
}
fn list(value: &Value, key: Field) -> Result<&Vec<Value>, Error> {
    field(value, key)?
        .as_array()
        .ok_or(Error::ProtocolError(key))
}
fn number<T: TryFrom<u64>>(value: &Value, key: Field) -> Result<T, Error> {
    field(value, key)?
        .as_u64()
        .and_then(|n| T::try_from(n).ok())
        .ok_or(Error::ProtocolError(key))
}
fn optional(value: &Value, key: Field) -> Result<Option<&str>, Error> {
    if value.get(key).is_none_or(Value::is_null) {
        Ok(None)
    } else {
        string(value, key).map(Some)
    }
}

impl RexDeliveryPort for CliRexDeliveryAdapter {
    fn server_status<'a>(
        &'a self,
        t: &'a VerifiedRexTarget,
    ) -> RexResult<'a, (RexInstanceId, u32)> {
        Box::pin(async move {
            let status = self.invoke(t, &["server", "status", "--json"]).await?;
            if number::<u64>(&status, "api_revision")? < OLDEST_API_REVISION {
                return Err(Error::RexTooOld);
            }
            let caller = field(&status, "you")?;
            let uid = number::<u32>(caller, "uid")?;
            if uid != geteuid().as_raw() || string(caller, "transport")? != "unix" {
                return Err(Error::InvalidPeer);
            }
            let mut called = None;
            for listener in list(&status, "listeners")? {
                let endpoint = RexServerUri::parse(string(listener, "endpoint")?);
                if endpoint.is_some_and(|endpoint| endpoint.path == t.server.path) {
                    called = Some(listener);
                }
            }
            let called = called.ok_or(Error::ProtocolError("listeners"))?;
            if string(called, "transport")? != "unix"
                || string(called, "admission")? != "peer_credentials"
            {
                return Err(Error::InvalidPeer);
            }
            Ok((
                RexInstanceId(
                    string(&status, "instance_id")?
                        .parse()
                        .map_err(|_| Error::ProtocolError("instance_id"))?,
                ),
                uid,
            ))
        })
    }
    fn inspect<'a>(&'a self, t: &'a VerifiedRexTarget) -> RexResult<'a, RexSessionId> {
        Box::pin(async move {
            let reply = self
                .invoke(t, &["block", "inspect", t.block().as_str(), "--json"])
                .await?;
            let block = field(&reply, "block")?;
            if string(block, "creator_name")? != "com.superlogical.terminal" {
                return Err(Error::NonTerminalBlock);
            }
            if string(block, "block_id")? != t.block().as_str() {
                return Err(Error::BlockClosed);
            }
            Ok(RexSessionId(string(&reply, "session_id")?.to_owned()))
        })
    }
    fn terminal_state<'a>(&'a self, t: &'a VerifiedRexTarget) -> RexResult<'a, TerminalState> {
        Box::pin(async move {
            let input = self.call(t, "input_mode", json!({})).await?;
            let modes = self.call(t, "modes", json!({})).await?;
            let mut keyboard_disabled = false;
            for mode in list(&modes, "modes")? {
                if string(mode, "name")? == "disable_keyboard" {
                    keyboard_disabled = boolean(mode, "set")?;
                }
            }
            let status = self.call(t, "program_status", json!({})).await?;
            let mut statuses = Vec::new();
            for record in list(&status, "records")? {
                let pid = match record.get("owner") {
                    None | Some(Value::Null) => None,
                    Some(owner) => Some(number(owner, "pid")?),
                };
                statuses.push((pid, string(record, "state")?.to_owned()));
            }
            Ok(TerminalState {
                canonical: boolean(&input, "canonical")?,
                echo: boolean(&input, "echo")?,
                signals: boolean(&input, "signals")?,
                keyboard_disabled,
                statuses,
            })
        })
    }
    fn focused<'a>(
        &'a self,
        t: &'a VerifiedRexTarget,
        sid: &'a RexSessionId,
    ) -> RexResult<'a, bool> {
        Box::pin(async move {
            let view = self.api(t, "session.view", sid).await?;
            if string(&view, "session_id")? != sid.0 {
                return Err(Error::ProtocolError("session_id"));
            }
            let Some(active) = optional(&view, "active_window_id")? else {
                return Ok(false);
            };
            for window in list(&view, "windows")? {
                if string(window, "window_id")? == active {
                    return Ok(optional(window, "focused_block_id")? == Some(t.block().as_str()));
                }
            }
            Err(Error::ProtocolError("active_window_id"))
        })
    }
    fn clients<'a>(
        &'a self,
        t: &'a VerifiedRexTarget,
        sid: &'a RexSessionId,
    ) -> RexResult<'a, Vec<RexSessionClient>> {
        Box::pin(async move {
            let reply = self.api(t, "session.list_clients", sid).await?;
            list(&reply, "clients")?
                .iter()
                .map(|client| {
                    if !client.is_object() {
                        return Err(Error::ProtocolError("clients"));
                    }
                    Ok(RexSessionClient {
                        connection_state: optional(client, "connection_state")?.map(str::to_owned),
                        kind: optional(field(client, "info")?, "kind")?.map(str::to_owned),
                    })
                })
                .collect()
        })
    }
    fn probe_composer<'a>(
        &'a self,
        t: &'a VerifiedRexTarget,
        harness: RexInteractiveHarness,
    ) -> RexResult<'a, ComposerState> {
        Box::pin(async move { Ok(probe_composer(harness, &self.styled_screen(t).await?)) })
    }
    fn process<'a>(&'a self, t: &'a VerifiedRexTarget) -> RexResult<'a, Option<Foreground>> {
        Box::pin(async move {
            let reply = self.call(t, "process", json!({})).await?;
            if reply.get("last_exit").is_some_and(|exit| !exit.is_null()) {
                return Ok(None);
            }
            let fg = field(&reply, "foreground")?;
            Ok(Some(Foreground {
                pid: number(fg, "pid")?,
                user_id: number(fg, "user_id")?,
                name: string(fg, "name")?.to_owned(),
                path: optional(fg, "path")?.map(str::to_owned),
                script: optional(fg, "script")?.map(str::to_owned),
            }))
        })
    }
    fn submit_nudge<'a>(
        &'a self,
        t: &'a VerifiedRexTarget,
        harness: RexInteractiveHarness,
        line: ReadyInputLine,
        kind: RexNudgeKind,
    ) -> RexResult<'a, RexNudgeKind> {
        Box::pin(async move {
            if let ReadyInputLine::HoldsOurLine(typed) = line {
                self.input(t, json!([{"key":"enter"}])).await?;
                return Ok(typed);
            }
            match harness {
                // Rex writes all parts at once, so no key can land between them.
                RexInteractiveHarness::Antigravity
                | RexInteractiveHarness::Claude
                | RexInteractiveHarness::Codex => {
                    self.input(t, json!([{"paste":kind.text()},{"key":"enter"}]))
                        .await?;
                }
                RexInteractiveHarness::Cursor => self.submit_in_two_steps(t, kind).await?,
            }
            Ok(kind)
        })
    }
}

impl CliRexDeliveryAdapter {
    async fn input(&self, t: &VerifiedRexTarget, parts: Value) -> Result<(), Error> {
        let reply = self.call(t, "input", json!({"parts":parts})).await?;
        number::<u64>(&reply, "bytes_written").map(|_| ())
    }
    async fn styled_screen(&self, t: &VerifiedRexTarget) -> Result<String, Error> {
        let params = json!({
            "format":"vt",
            "area":{"from":{"tag":"active","x":0,"y":0}},
            "trim":true,
            "extra_cursor":true,
            "max_bytes":MAX_SCREEN_BYTES
        });
        let reply = self.call(t, "format", params).await?;
        if reply.get("id").is_some_and(|id| !id.is_null()) {
            // The rest stayed with Rex. A cut screen has no cursor, so it reads as not recognised.
            return Ok(String::new());
        }
        // A blank screen has empty content, so only a missing or odd field is an error.
        field(&reply, "content")?
            .as_str()
            .map(str::to_owned)
            .ok_or(Error::ProtocolError("content"))
    }
    /// Cursor takes an Enter in the same write as a paste for a line break. So Enter comes in a
    /// write of its own, directly after a look that found exactly our line and nothing else.
    /// Otherwise the line stays: a key that removes it could as well remove the owner's text.
    async fn submit_in_two_steps(
        &self,
        t: &VerifiedRexTarget,
        kind: RexNudgeKind,
    ) -> Result<(), Error> {
        let cursor = RexInteractiveHarness::Cursor;
        self.input(t, json!([{"paste":kind.text()}])).await?;
        for _ in 0..LOOKS_FOR_TYPED_LINE {
            match probe_composer(cursor, &self.styled_screen(t).await?) {
                ComposerState::HoldsOurLine(typed) if typed == kind => {
                    return self.input(t, json!([{"key":"enter"}])).await;
                }
                // Not drawn yet.
                ComposerState::Empty => self.clock.sleep_for(LOOK_INTERVAL).await,
                ComposerState::HoldsOurLine(_)
                | ComposerState::NonEmpty
                | ComposerState::ProgramWorking
                | ComposerState::Unrecognized => break,
            }
        }
        tracing::warn!(
            block = t.block().as_str(),
            "our line stays unsent in a Cursor pane"
        );
        Err(Error::LineLeftUnsent)
    }
}

#[cfg(test)]
#[path = "cli_adapter_test.rs"]
mod tests;
