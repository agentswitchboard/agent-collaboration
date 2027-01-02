//! Command vocabulary, option validation and native argument preservation.
#[path = "cli_argument_parsing/serve_command.rs"]
mod serve_command;
pub(super) use serve_command::ServeCommand;

#[cfg(test)]
#[path = "cli_argument_parsing/debug_plaintext_tests.rs"]
mod debug_plaintext_tests;

use super::setup_command::SetupCommand;
use super::{
    AccountCommand, CliError, DEFAULT_ROUTER_PORT, HostCommand, LiveCommand, QuotaCommand, Shell,
    router_secret_root_or_default,
};
use std::ffi::OsString;
use std::num::NonZeroU64;
use std::path::PathBuf;

#[cfg(unix)]
use crate::enrollment_command::{
    ENROLL_HELP, EnrollArguments, EnrollCommandError, EnrollmentStatusArguments, STATUS_HELP,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum CliCommand {
    Setup(SetupCommand),
    Serve(ServeCommand),
    Token(TokenCommand),
    Profile(ProfileCommand),
    Account(AccountCommand),
    HarnessAccount(crate::harness_account_command::HarnessAccountCommand),
    Quota(QuotaCommand),
    Live(LiveCommand),
    Host(HostCommand),
    Doctor(crate::doctor_command::DoctorCommand),
    /// `codex-router session admit`: admit a directly opened interactive chat.
    Session(crate::session_command::SessionCommand),
    #[cfg(unix)]
    Central(super::central_command::CentralCommand),
    #[cfg(unix)]
    Enroll(EnrollArguments),
    #[cfg(unix)]
    EnrollmentStatus(EnrollmentStatusArguments),
    /// Carries a stdio MCP client to one Router MCP endpoint (D84); started
    /// by an agent the Router configured with it, never by a person.
    McpStdioBridge {
        url: String,
        /// `--re2-schema-patterns`: the client compiles patterns with RE2.
        re2_schema_patterns: bool,
        /// Optional `0600` file containing the per-session Hop 1 MCP bearer token.
        bearer_token_file: Option<PathBuf>,
    },
    Version,
    Help(&'static str),
}

impl CliCommand {
    pub(super) fn parse<I>(args: I) -> Result<Self, CliError>
    where
        I: IntoIterator<Item = OsString>,
    {
        let mut parser = ArgumentParser::new(args.into_iter().collect());
        let Some(command) = parser.next_string()? else {
            return Ok(Self::Help(super::HELP_TEXT));
        };
        if is_binary_name(&command) {
            let Some(command_after_binary_name) = parser.next_string()? else {
                return Ok(Self::Help(super::HELP_TEXT));
            };
            return Self::parse_after_binary(command_after_binary_name, &mut parser);
        }

        Self::parse_after_binary(command, &mut parser)
    }

    fn parse_after_binary(command: String, parser: &mut ArgumentParser) -> Result<Self, CliError> {
        match command.as_str() {
            "setup" => parse_setup(parser),
            "serve" => {
                if parser.next_if_help()? {
                    parser.reject_remaining()?;
                    return Ok(Self::Help(serve_command::HELP_TEXT));
                }
                Ok(Self::Serve(ServeCommand::parse(parser)?))
            }
            "profile" => Ok(Self::Profile(ProfileCommand::parse(parser)?)),
            "doctor" => {
                let arguments = parser.remaining_arguments();
                if matches!(arguments.as_slice(), [help] if help == "help") {
                    return Ok(Self::Help(crate::doctor_command::DOCTOR_HELP));
                }
                match crate::doctor_command::DoctorCommand::parse(arguments)
                    .map_err(|message| CliError::DoctorParse { message })?
                {
                    crate::doctor_command::DoctorParseOutcome::Help => {
                        Ok(Self::Help(crate::doctor_command::DOCTOR_HELP))
                    }
                    crate::doctor_command::DoctorParseOutcome::Run(command) => {
                        Ok(Self::Doctor(command))
                    }
                }
            }
            "token" => Ok(Self::Token(TokenCommand::parse(parser)?)),
            "harness-account" => {
                crate::harness_account_command::parse(parser.remaining_arguments())
                    .map(Self::HarnessAccount)
                    .map_err(CliError::HarnessAccount)
            }
            "account" => Ok(Self::Account(AccountCommand::parse(parser)?)),
            "quota" => Ok(Self::Quota(QuotaCommand::parse(parser)?)),
            "live" => Ok(Self::Live(LiveCommand::parse(parser)?)),
            #[cfg(unix)]
            "central" => Ok(Self::Central(
                super::central_command::CentralCommand::parse(parser.remaining_arguments())?,
            )),
            #[cfg(unix)]
            "enroll" => {
                let arguments = parser.remaining_arguments();
                if is_enrollment_help(&arguments) {
                    return Ok(Self::Help(ENROLL_HELP));
                }
                Ok(Self::Enroll(EnrollArguments::parse(arguments)?))
            }
            #[cfg(unix)]
            "enrollment" => {
                let arguments = parser.remaining_arguments();
                match arguments.as_slice() {
                    [status, rest @ ..] if status == "status" => {
                        if is_enrollment_help(rest) {
                            return Ok(Self::Help(STATUS_HELP));
                        }
                        Ok(Self::EnrollmentStatus(EnrollmentStatusArguments::parse(
                            rest.iter().cloned(),
                        )?))
                    }
                    arguments if is_enrollment_help(arguments) => Ok(Self::Help(STATUS_HELP)),
                    _ => Err(EnrollCommandError::StatusArguments.into()),
                }
            }
            "session" => Ok(Self::Session(
                crate::session_command::SessionCommand::parse(parser.remaining_arguments())?,
            )),
            "host" => Ok(Self::Host(
                HostCommand::parse(parser.remaining_arguments())
                    .map_err(|message| CliError::HostParse { message })?,
            )),
            "mcp-stdio-bridge" => {
                let mut url: Option<String> = None;
                let mut re2_schema_patterns = false;
                let mut bearer_token_file: Option<PathBuf> = None;
                while let Some(flag) = parser.next_string()? {
                    match flag.as_str() {
                        "--re2-schema-patterns" if !re2_schema_patterns => {
                            re2_schema_patterns = true;
                        }
                        "--url" if url.is_none() => {
                            url = Some(parser.next_string()?.ok_or(CliError::McpStdioBridgeUsage)?);
                        }
                        "--bearer-token-file" if bearer_token_file.is_none() => {
                            let path =
                                parser.next_string()?.ok_or(CliError::McpStdioBridgeUsage)?;
                            bearer_token_file = Some(PathBuf::from(path));
                        }
                        _ => return Err(CliError::McpStdioBridgeUsage),
                    }
                }
                let Some(url) = url else {
                    return Err(CliError::McpStdioBridgeUsage);
                };
                Ok(Self::McpStdioBridge {
                    url,
                    re2_schema_patterns,
                    bearer_token_file,
                })
            }
            "--version" | "-V" | "version" => {
                parser.reject_remaining()?;
                Ok(Self::Version)
            }
            "--help" | "-h" | "help" => Ok(Self::Help(super::HELP_TEXT)),
            unknown => Err(CliError::UnknownCommand {
                command: unknown.to_owned(),
            }),
        }
    }
}

#[cfg(unix)]
fn is_enrollment_help(arguments: &[OsString]) -> bool {
    matches!(arguments, [help] if help == "--help" || help == "-h" || help == "help")
}

fn is_binary_name(command: &str) -> bool {
    std::path::Path::new(command)
        .file_name()
        .and_then(|file_name| file_name.to_str())
        == Some("codex-router")
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum TokenCommand {
    Init { router_root: PathBuf },
    Rotate { router_root: PathBuf },
    Export { router_root: PathBuf, shell: Shell },
}

impl TokenCommand {
    fn parse(parser: &mut ArgumentParser) -> Result<Self, CliError> {
        let Some(command) = parser.next_string()? else {
            return Err(CliError::MissingCommand {
                command: "token".to_owned(),
            });
        };

        match command.as_str() {
            "init" => {
                let options = TokenRootOptions::parse(parser)?;
                let router_root = options.router_root()?;
                Ok(Self::Init { router_root })
            }
            "rotate" => {
                let options = TokenRootOptions::parse(parser)?;
                let router_root = options.router_root()?;
                Ok(Self::Rotate { router_root })
            }
            "export" => {
                let options = TokenExportOptions::parse(parser)?;
                let shell = options.shell;
                let router_root = options.router_root()?;
                Ok(Self::Export { router_root, shell })
            }
            unknown => Err(CliError::UnknownCommand {
                command: format!("token {unknown}"),
            }),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct TokenRootOptions {
    router_root: Option<PathBuf>,
}

impl TokenRootOptions {
    fn parse(parser: &mut ArgumentParser) -> Result<Self, CliError> {
        let mut options = Self { router_root: None };

        while let Some(argument) = parser.next_string()? {
            match argument.as_str() {
                "--router-root" => {
                    let value = parser.next_required_value("--router-root")?;
                    options.router_root = Some(PathBuf::from(value));
                }
                unknown => {
                    return Err(CliError::UnknownOption {
                        option: unknown.to_owned(),
                    });
                }
            }
        }

        Ok(options)
    }

    fn router_root(self) -> Result<PathBuf, CliError> {
        router_secret_root_or_default(self.router_root)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct TokenExportOptions {
    router_root: Option<PathBuf>,
    shell: Shell,
}

impl TokenExportOptions {
    fn parse(parser: &mut ArgumentParser) -> Result<Self, CliError> {
        let mut options = Self {
            router_root: None,
            shell: Shell::Posix,
        };

        while let Some(argument) = parser.next_string()? {
            match argument.as_str() {
                "--router-root" => {
                    let value = parser.next_required_value("--router-root")?;
                    options.router_root = Some(PathBuf::from(value));
                }
                "--shell" => {
                    let value = parser.next_required_value("--shell")?;
                    options.shell = parse_shell(&value)?;
                }
                unknown => {
                    return Err(CliError::UnknownOption {
                        option: unknown.to_owned(),
                    });
                }
            }
        }

        Ok(options)
    }

    fn router_root(self) -> Result<PathBuf, CliError> {
        router_secret_root_or_default(self.router_root)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum ProfileCommand {
    Print {
        port: u16,
    },
    Doctor,
    Write {
        port: u16,
        codex_home: PathBuf,
        dry_run: bool,
        approve_codex_home_write: bool,
    },
}

impl ProfileCommand {
    fn parse(parser: &mut ArgumentParser) -> Result<Self, CliError> {
        let Some(command) = parser.next_string()? else {
            return Err(CliError::MissingCommand {
                command: "profile".to_owned(),
            });
        };

        match command.as_str() {
            "print" => {
                let options = ProfileOptions::parse(parser)?;
                Ok(Self::Print { port: options.port })
            }
            "doctor" => {
                parser.reject_remaining()?;
                Ok(Self::Doctor)
            }
            "write" => {
                let options = ProfileOptions::parse(parser)?;
                let ProfileOptions {
                    port,
                    codex_home,
                    dry_run,
                    approve_codex_home_write,
                } = options;
                let codex_home = codex_home.ok_or(CliError::MissingOption {
                    option: "--codex-home",
                })?;
                Ok(Self::Write {
                    port,
                    codex_home,
                    dry_run,
                    approve_codex_home_write,
                })
            }
            unknown => Err(CliError::UnknownCommand {
                command: format!("profile {unknown}"),
            }),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct ProfileOptions {
    port: u16,
    codex_home: Option<PathBuf>,
    dry_run: bool,
    approve_codex_home_write: bool,
}

impl ProfileOptions {
    fn parse(parser: &mut ArgumentParser) -> Result<Self, CliError> {
        let mut options = Self {
            port: DEFAULT_ROUTER_PORT,
            codex_home: None,
            dry_run: false,
            approve_codex_home_write: false,
        };

        while let Some(argument) = parser.next_string()? {
            match argument.as_str() {
                "--port" => {
                    let value = parser.next_required_value("--port")?;
                    options.port = parse_port(&value)?;
                }
                "--codex-home" => {
                    let value = parser.next_required_value("--codex-home")?;
                    options.codex_home = Some(PathBuf::from(value));
                }
                "--dry-run" => {
                    options.dry_run = true;
                }
                "--approve-codex-home-write" => {
                    options.approve_codex_home_write = true;
                }
                unknown => {
                    return Err(CliError::UnknownOption {
                        option: unknown.to_owned(),
                    });
                }
            }
        }

        Ok(options)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ArgumentParser {
    arguments: Vec<OsString>,
    index: usize,
}

impl ArgumentParser {
    pub(super) fn new(arguments: Vec<OsString>) -> Self {
        Self {
            arguments,
            index: 0,
        }
    }

    pub(crate) fn next_string(&mut self) -> Result<Option<String>, CliError> {
        let Some(argument) = self.arguments.get(self.index) else {
            return Ok(None);
        };
        self.index += 1;
        argument
            .clone()
            .into_string()
            .map(Some)
            .map_err(|value| CliError::NonUtf8Argument { value })
    }

    pub(crate) fn next_if_help(&mut self) -> Result<bool, CliError> {
        let Some(argument) = self.arguments.get(self.index) else {
            return Ok(false);
        };
        let argument = argument
            .clone()
            .into_string()
            .map_err(|value| CliError::NonUtf8Argument { value })?;
        if matches!(argument.as_str(), "--help" | "-h" | "help") {
            self.index += 1;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    pub(crate) fn next_required_value(&mut self, option: &'static str) -> Result<String, CliError> {
        self.next_string()?
            .ok_or(CliError::MissingOptionValue { option })
    }

    pub(crate) fn reject_remaining(&mut self) -> Result<(), CliError> {
        if let Some(argument) = self.next_string()? {
            return Err(CliError::UnknownOption { option: argument });
        }
        Ok(())
    }

    pub(crate) fn remaining_arguments(&mut self) -> Vec<OsString> {
        let remaining = self
            .arguments
            .get(self.index..)
            .map_or_else(Vec::new, <[OsString]>::to_vec);
        self.index = self.arguments.len();
        remaining
    }
}

fn parse_port(value: &str) -> Result<u16, CliError> {
    let port = value.parse::<u16>().map_err(|_| CliError::InvalidPort {
        value: value.to_owned(),
    })?;
    if port == 0 {
        return Err(CliError::InvalidPort {
            value: value.to_owned(),
        });
    }

    Ok(port)
}

fn parse_shell(value: &str) -> Result<Shell, CliError> {
    match value {
        "posix" => Ok(Shell::Posix),
        other => Err(CliError::InvalidShell {
            value: other.to_owned(),
        }),
    }
}

fn parse_u64_option(option: &'static str, value: &str) -> Result<u64, CliError> {
    value
        .parse::<u64>()
        .map_err(|_| CliError::InvalidNumericOption {
            option,
            value: value.to_owned(),
        })
}

fn parse_nonzero_u64_option(option: &'static str, value: &str) -> Result<NonZeroU64, CliError> {
    let parsed_value = parse_u64_option(option, value)?;
    NonZeroU64::new(parsed_value).ok_or_else(|| CliError::ZeroNumericOption {
        option,
        value: value.to_owned(),
    })
}

fn parse_usize_option(option: &'static str, value: &str) -> Result<usize, CliError> {
    value
        .parse::<usize>()
        .map_err(|_| CliError::InvalidNumericOption {
            option,
            value: value.to_owned(),
        })
}

const SETUP_HELP: &str = "codex-router setup show|apply|undo [--home PATH] [--router-root PATH] [--router-origin URL] [--json]\n";

fn parse_setup(parser: &mut ArgumentParser) -> Result<CliCommand, CliError> {
    use switchboard_harness_setup::SetupAction;
    let verb = parser.next_string()?;
    let action = match verb.as_deref() {
        Some("show") => SetupAction::Show,
        Some("apply") => SetupAction::Apply,
        Some("undo") => SetupAction::Undo,
        None | Some("help" | "-h" | "--help") => {
            parser.reject_remaining()?;
            return Ok(CliCommand::Help(SETUP_HELP));
        }
        Some(other) => {
            return Err(CliError::UnknownOption {
                option: other.into(),
            });
        }
    };
    let mut command = SetupCommand {
        action,
        home: None,
        root: None,
        origin: None,
        json: false,
    };
    while let Some(option) = parser.next_string()? {
        match option.as_str() {
            "--home" if command.home.is_none() => {
                command.home = Some(parser.next_required_value("--home")?.into())
            }
            "--router-root" if command.root.is_none() => {
                command.root = Some(parser.next_required_value("--router-root")?.into())
            }
            "--router-origin" if command.origin.is_none() => {
                command.origin = Some(parser.next_required_value("--router-origin")?)
            }
            "--json" if !command.json => command.json = true,
            "-h" | "--help" => return Ok(CliCommand::Help(SETUP_HELP)),
            _ => return Err(CliError::UnknownOption { option }),
        }
    }
    Ok(CliCommand::Setup(command))
}

#[cfg(test)]
#[path = "cli_argument_parsing_test.rs"]
mod tests;
