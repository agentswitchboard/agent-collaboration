//! One complete default-workspace display assembled across bounded operator exchanges.
use super::{ADMIT_REQUEST_DEADLINE, SessionCommandError as Error};
use crate::host_command::operator_client::send_operator_request_streaming;
use codex_router_host::{
    HostCoordinationPaths, HostTerminalResponse, OperatorFrame, OperatorRequest,
    TerminalClassification, WorkspaceAction, WorkspaceEntry, WorkspacePage, WorkspaceReply,
};
use std::{
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct DefaultWorkspaceCommand {
    action: WorkspaceAction,
    pub(super) router_root: Option<PathBuf>,
    json: bool,
}

pub(super) fn canonical(path: &Path) -> Result<String, Error> {
    let dir = path
        .canonicalize()
        .map_err(|_| Error::Usage("folder must exist".into()))?;
    if !dir.is_dir() {
        return Err(Error::Usage("expected a directory".into()));
    }
    dir.into_os_string()
        .into_string()
        .map_err(|_| Error::Usage("directory must be valid Unicode".into()))
}

pub(super) async fn exchange(
    socket: &Path,
    action: WorkspaceAction,
    budget: Duration,
) -> Result<WorkspaceReply, Error> {
    let request = OperatorRequest::SessionWorkspace { action };
    let frames = send_operator_request_streaming(socket, request.clone(), budget, |_| {}).await?;
    let Some(OperatorFrame::Terminal(terminal)) = frames.last() else {
        return Err(Error::MissingAdmittedSession);
    };
    read_reply(&request, terminal)
}

pub(super) fn read_reply(
    request: &OperatorRequest,
    terminal: &HostTerminalResponse,
) -> Result<WorkspaceReply, Error> {
    if terminal.request() != request {
        return Err(Error::Refused(
            "operator answered a different request".into(),
        ));
    }
    if terminal.classification() != TerminalClassification::Succeeded {
        return Err(Error::Refused(terminal.message().to_owned()));
    }
    match terminal.workspace_reply() {
        Some(WorkspaceReply::Refused { reason }) => Err(Error::Selection(reason.clone())),
        Some(answer) => Ok(answer.clone()),
        None => Err(Error::MissingAdmittedSession),
    }
}

impl DefaultWorkspaceCommand {
    pub(crate) fn parse(args: Vec<String>) -> Result<Self, Error> {
        let mut args = args.into_iter();
        let action = args
            .next()
            .ok_or_else(|| Error::Usage("expected show, set or clear".into()))?;
        let id = if action == "set" {
            Some(
                args.next()
                    .ok_or_else(|| Error::Usage("set needs a workspace ID".into()))?
                    .parse()
                    .map_err(|_| Error::Usage("invalid workspace ID".into()))?,
            )
        } else {
            None
        };
        let (mut json, mut folder, mut router_root) = (false, None, None);
        while let Some(flag) = args.next() {
            let mut value = || {
                args.next()
                    .filter(|v| !v.is_empty() && !v.starts_with("--"))
                    .ok_or_else(|| Error::Usage(format!("{flag} needs a value")))
            };
            match flag.as_str() {
                "--folder" if folder.is_none() => folder = Some(canonical(Path::new(&value()?))?),
                "--router-root" if router_root.is_none() => {
                    router_root = Some(PathBuf::from(value()?))
                }
                "--json" if !json => json = true,
                _ => return Err(Error::Usage(format!("unexpected argument {flag}"))),
            }
        }
        let action = match (action.as_str(), id) {
            ("show", None) => WorkspaceAction::Show {
                folder: match folder {
                    Some(value) => value,
                    None => canonical(Path::new("."))?,
                },
                cursor: None,
            },
            ("set", Some(workspace_id)) => WorkspaceAction::Set {
                folder,
                workspace_id,
            },
            ("clear", None) => WorkspaceAction::Clear { folder },
            _ => return Err(Error::Usage("expected show, set or clear".into())),
        };
        Ok(Self {
            action,
            router_root,
            json,
        })
    }

    pub(crate) async fn run(self, stdout: &mut impl Write) -> Result<(), crate::CliError> {
        let root = crate::router_root_or_default(self.router_root)?;
        let paths = HostCoordinationPaths::for_router_root(&root);
        let result = collect(paths.operator_socket(), self.action).await;
        if self.json
            && let Err(Error::Selection(reason)) = &result
        {
            write_refusal(stdout, reason)?;
        }
        write_reply(stdout, result?, self.json).map_err(Error::Output)?;
        Ok(())
    }
}

pub(super) fn write_refusal(
    stdout: &mut impl Write,
    reason: &codex_router_host::WorkspaceSelectionError,
) -> Result<(), Error> {
    serde_json::to_writer(&mut *stdout, reason).map_err(|_| Error::MissingAdmittedSession)?;
    writeln!(stdout).map_err(Error::Output)
}

async fn collect(socket: &Path, mut action: WorkspaceAction) -> Result<WorkspaceReply, Error> {
    let invalid = || Error::Refused("inconsistent workspace page".into());
    let mut pages: Option<WorkspacePage> = None;
    let mut previous = None;
    loop {
        let reply = exchange(socket, action.clone(), ADMIT_REQUEST_DEADLINE).await?;
        let mut page = match (&action, reply) {
            (WorkspaceAction::Show { .. }, WorkspaceReply::Page { page }) => page,
            (WorkspaceAction::Set { .. }, answer @ WorkspaceReply::Set {})
            | (
                WorkspaceAction::Clear { .. },
                answer @ (WorkspaceReply::Cleared {} | WorkspaceReply::NotSet {}),
            ) => return Ok(answer),
            _ => return Err(invalid()),
        };
        let expected = pages.as_ref().map_or(0, |prior| prior.entries.len());
        if page.offset != expected
            || page.entries.len() > page.total.saturating_sub(expected)
            || pages.as_ref().is_some_and(|prior| {
                prior.total != page.total
                    || prior.snapshot != page.snapshot
                    || prior.selection != page.selection
                    || prior.mac_default != page.mac_default
            })
        {
            return Err(invalid());
        }
        for entry in &page.entries {
            let key = match entry {
                WorkspaceEntry::Allowed { workspace_id, .. } => {
                    (0, workspace_id.as_str().to_owned())
                }
                WorkspaceEntry::Folder { folder, .. } => (1, folder.clone()),
            };
            if previous.as_ref().is_some_and(|last| last >= &key) {
                return Err(invalid());
            }
            previous = Some(key);
        }
        let next = page.next.take();
        let count = expected + page.entries.len();
        if let Some(prior) = pages.as_mut() {
            prior.entries.append(&mut page.entries);
        } else {
            pages = Some(page);
        }
        let all = pages.as_ref().ok_or_else(invalid)?;
        match next {
            None if count == all.total => {
                return Ok(WorkspaceReply::Page {
                    page: pages.ok_or_else(invalid)?,
                });
            }
            Some(cursor)
                if cursor.offset == count
                    && count > expected
                    && count < all.total
                    && cursor.snapshot == all.snapshot =>
            {
                let WorkspaceAction::Show { folder, .. } = action else {
                    return Err(invalid());
                };
                action = WorkspaceAction::Show {
                    folder,
                    cursor: Some(cursor),
                };
            }
            _ => return Err(invalid()),
        }
    }
}

fn write_reply(stdout: &mut impl Write, reply: WorkspaceReply, json: bool) -> std::io::Result<()> {
    if json {
        serde_json::to_writer(&mut *stdout, &reply)?;
        return writeln!(stdout);
    }
    match reply {
        WorkspaceReply::Page { page } => {
            for entry in page.entries {
                match entry {
                    WorkspaceEntry::Allowed { workspace_id, name } => writeln!(
                        stdout,
                        "{}  {}",
                        workspace_id.as_str(),
                        name.escape_default()
                    )?,
                    WorkspaceEntry::Folder {
                        folder,
                        workspace_id,
                    } => writeln!(
                        stdout,
                        "{} → {}",
                        folder.escape_default(),
                        workspace_id.as_str()
                    )?,
                }
            }
            writeln!(
                stdout,
                "Mac default: {}",
                page.mac_default.as_ref().map_or("notSet", |id| id.as_str())
            )?;
            match page.selection {
                Ok(choice) => writeln!(
                    stdout,
                    "Selected {} ({})",
                    choice.workspace_id.as_str(),
                    choice.workspace_source.as_str()
                ),
                Err(reason) => writeln!(stdout, "{reason}"),
            }
        }
        WorkspaceReply::Set {} => writeln!(stdout, "set"),
        WorkspaceReply::Cleared {} => writeln!(stdout, "cleared"),
        WorkspaceReply::NotSet {} => writeln!(stdout, "notSet"),
        _ => Err(std::io::Error::other("unexpected workspace reply")),
    }
}
