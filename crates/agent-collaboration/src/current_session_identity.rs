//! Resolves the calling agent's own session from the harness that runs its tools.
//!
//! Each supported harness exports its conversation ID into tool processes. The shared
//! MCP server never sees that environment, so the CLI is the only place Router can
//! learn "who am I" without the caller declaring it by hand.
use collaboration_client::protocol::{EndpointRef, SessionRef, UuidIdentity};
use std::ffi::OsString;

/// One harness whose tool environment names the current conversation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct SessionHarness {
    pub environment_variable: &'static str,
    pub endpoint_id: &'static str,
}

pub(crate) const FALLBACK_SESSION_ID_ENV: &str = "SWITCHBOARD_SESSION_ID";

pub(crate) const SESSION_HARNESSES: [SessionHarness; 4] = [
    SessionHarness {
        environment_variable: "CODEX_THREAD_ID",
        endpoint_id: "codex-local",
    },
    SessionHarness {
        environment_variable: "CLAUDE_CODE_SESSION_ID",
        endpoint_id: "claude-local",
    },
    SessionHarness {
        environment_variable: "CURSOR_CONVERSATION_ID",
        endpoint_id: "cursor-local",
    },
    SessionHarness {
        environment_variable: "ANTIGRAVITY_CONVERSATION_ID",
        endpoint_id: "antigravity-local",
    },
];

/// Where the calling session ID came from in the process environment.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SessionIdentitySource {
    Harness(SessionHarness),
    SwitchboardOverride,
}

impl SessionIdentitySource {
    pub(crate) const fn environment_variable(self) -> &'static str {
        match self {
            Self::Harness(harness) => harness.environment_variable,
            Self::SwitchboardOverride => FALLBACK_SESSION_ID_ENV,
        }
    }
}

/// The calling session identity, either from `SWITCHBOARD_SESSION_ID` or one harness variable.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct CallerSessionIdentity {
    pub source: SessionIdentitySource,
    pub session_id: String,
}

/// The harness-reported session, before it is bound to a Router service.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct HarnessSessionIdentity {
    pub harness: SessionHarness,
    pub session_id: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum CurrentSessionIdentityError {
    Missing,
    Ambiguous { variables: Vec<&'static str> },
    NotUnicode { variable: &'static str },
}

impl CurrentSessionIdentityError {
    /// Formatting for harness-bound commands (`conversation create/prompt/settings`) that require
    /// an endpoint-bound `SessionRef` and therefore do not read `SWITCHBOARD_SESSION_ID`.
    pub(crate) fn harness_only_message(&self) -> String {
        let supported = SESSION_HARNESSES
            .iter()
            .map(|harness| harness.environment_variable)
            .collect::<Vec<_>>()
            .join(", ");
        match self {
            Self::Missing => format!(
                "current session identity unavailable: set exactly one of {supported} or pass --from with an explicit SessionRef"
            ),
            Self::Ambiguous { variables } => format!(
                "current session identity is ambiguous: {} are set together; pass --from with an explicit SessionRef",
                variables.join(" and ")
            ),
            Self::NotUnicode { variable } => format!(
                "{variable} must contain a non-empty session ID without NUL or invalid Unicode"
            ),
        }
    }
}

impl std::fmt::Display for CurrentSessionIdentityError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let supported = SESSION_HARNESSES
            .iter()
            .map(|harness| harness.environment_variable)
            .collect::<Vec<_>>()
            .join(", ");
        match self {
            Self::Missing => write!(
                formatter,
                "current session identity unavailable: set {FALLBACK_SESSION_ID_ENV} (or exactly one of {supported}) and verify with `agent-collaboration whoami`"
            ),
            Self::Ambiguous { variables } => write!(
                formatter,
                "current session identity is ambiguous: {} are set together; set {FALLBACK_SESSION_ID_ENV} to override explicitly (or pass an explicit SessionRef) and verify with `agent-collaboration whoami`",
                variables.join(" and ")
            ),
            Self::NotUnicode { variable } => {
                write!(
                    formatter,
                    "{variable} must contain a non-empty session ID without NUL or invalid Unicode"
                )
            }
        }
    }
}

/// Reads the calling session ID for endpoint-free commands (`message`, board tools, `whoami`).
///
/// Precedence: explicit non-empty `SWITCHBOARD_SESSION_ID` overrides harness variables
/// (useful when no harness variable is exported or nested shells export conflicting ones);
/// otherwise exactly one of the four harness variables must be set.
pub(crate) fn read_caller_session_identity()
-> Result<CallerSessionIdentity, CurrentSessionIdentityError> {
    resolve_caller_session_identity(|name| std::env::var_os(name))
}

/// Resolves the calling session ID with explicit `SWITCHBOARD_SESSION_ID` override and
/// single-harness auto-detection fallback.
pub(crate) fn resolve_caller_session_identity(
    read_variable: impl Fn(&str) -> Option<OsString>,
) -> Result<CallerSessionIdentity, CurrentSessionIdentityError> {
    if let Some(value) = read_variable(FALLBACK_SESSION_ID_ENV)
        .filter(|value| !value.is_empty() && value.to_str().is_none_or(|s| !s.trim().is_empty()))
    {
        let session_id =
            value
                .into_string()
                .map_err(|_| CurrentSessionIdentityError::NotUnicode {
                    variable: FALLBACK_SESSION_ID_ENV,
                })?;
        return Ok(CallerSessionIdentity {
            source: SessionIdentitySource::SwitchboardOverride,
            session_id,
        });
    }
    let harness = resolve_harness_session_identity(read_variable)?;
    Ok(CallerSessionIdentity {
        source: SessionIdentitySource::Harness(harness.harness),
        session_id: harness.session_id,
    })
}

/// Reads the process environment of the calling agent's tool invocation for harness-bound commands.
pub(crate) fn read_harness_session_identity()
-> Result<HarnessSessionIdentity, CurrentSessionIdentityError> {
    resolve_harness_session_identity(|name| std::env::var_os(name))
}

/// Exactly one harness variable must be set; nested harnesses are refused, not guessed.
pub(crate) fn resolve_harness_session_identity(
    read_variable: impl Fn(&str) -> Option<OsString>,
) -> Result<HarnessSessionIdentity, CurrentSessionIdentityError> {
    let present = SESSION_HARNESSES
        .iter()
        .filter_map(|harness| {
            read_variable(harness.environment_variable)
                .filter(|value| !value.is_empty())
                .map(|value| (*harness, value))
        })
        .collect::<Vec<_>>();
    match present.as_slice() {
        [] => Err(CurrentSessionIdentityError::Missing),
        [(harness, value)] => {
            let session_id = value.clone().into_string().map_err(|_| {
                CurrentSessionIdentityError::NotUnicode {
                    variable: harness.environment_variable,
                }
            })?;
            Ok(HarnessSessionIdentity {
                harness: *harness,
                session_id,
            })
        }
        several => Err(CurrentSessionIdentityError::Ambiguous {
            variables: several
                .iter()
                .map(|(harness, _)| harness.environment_variable)
                .collect(),
        }),
    }
}

impl HarnessSessionIdentity {
    /// Binds the harness session to the Router service that owns its endpoint.
    pub(crate) fn session_ref(&self, service_id: &UuidIdentity) -> Result<SessionRef, String> {
        Ok(SessionRef {
            endpoint: EndpointRef {
                service_id: service_id.clone(),
                endpoint_id: self
                    .harness
                    .endpoint_id
                    .to_owned()
                    .try_into()
                    .map_err(|_| "invalid endpoint".to_owned())?,
            },
            session_id: self.session_id.clone().try_into().map_err(|_| {
                format!(
                    "{} must contain a non-empty session ID without NUL",
                    self.harness.environment_variable
                )
            })?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CurrentSessionIdentityError, FALLBACK_SESSION_ID_ENV, SessionIdentitySource,
        resolve_caller_session_identity, resolve_harness_session_identity,
    };
    use std::{collections::HashMap, ffi::OsString};

    fn environment(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> + use<> {
        let values = pairs
            .iter()
            .map(|(name, value)| ((*name).to_owned(), OsString::from(*value)))
            .collect::<HashMap<_, _>>();
        move |name| values.get(name).cloned()
    }

    #[test]
    fn each_harness_variable_maps_to_its_local_endpoint() {
        for (variable, endpoint_id) in [
            ("CODEX_THREAD_ID", "codex-local"),
            ("CLAUDE_CODE_SESSION_ID", "claude-local"),
            ("CURSOR_CONVERSATION_ID", "cursor-local"),
            ("ANTIGRAVITY_CONVERSATION_ID", "antigravity-local"),
        ] {
            // Arrange
            let read = environment(&[(variable, "session-1")]);

            // Act
            let identity = resolve_harness_session_identity(read).expect("single harness");

            // Assert
            assert_eq!(identity.harness.endpoint_id, endpoint_id);
            assert_eq!(identity.session_id, "session-1");
        }
    }

    #[test]
    fn empty_values_count_as_absent() {
        let read = environment(&[("CODEX_THREAD_ID", ""), ("CURSOR_CONVERSATION_ID", "c-1")]);

        let identity = resolve_harness_session_identity(read).expect("empty ignored");

        assert_eq!(identity.harness.endpoint_id, "cursor-local");
    }

    #[test]
    fn missing_and_nested_harnesses_are_refused() {
        assert_eq!(
            resolve_harness_session_identity(environment(&[])),
            Err(CurrentSessionIdentityError::Missing)
        );
        assert_eq!(
            resolve_harness_session_identity(environment(&[
                ("CODEX_THREAD_ID", "t-1"),
                ("CURSOR_CONVERSATION_ID", "c-1"),
            ])),
            Err(CurrentSessionIdentityError::Ambiguous {
                variables: vec!["CODEX_THREAD_ID", "CURSOR_CONVERSATION_ID"],
            })
        );
        assert_eq!(
            resolve_harness_session_identity(environment(&[
                ("CLAUDE_CODE_SESSION_ID", "s-1"),
                ("ANTIGRAVITY_CONVERSATION_ID", "a-1"),
            ])),
            Err(CurrentSessionIdentityError::Ambiguous {
                variables: vec!["CLAUDE_CODE_SESSION_ID", "ANTIGRAVITY_CONVERSATION_ID"],
            })
        );
    }

    #[test]
    fn switchboard_session_id_provides_fallback_and_explicit_override() {
        let fallback = resolve_caller_session_identity(environment(&[(
            FALLBACK_SESSION_ID_ENV,
            "agy-session-1",
        )]))
        .expect("SWITCHBOARD_SESSION_ID fallback");
        assert_eq!(fallback.source, SessionIdentitySource::SwitchboardOverride);
        assert_eq!(fallback.session_id, "agy-session-1");

        // Explicit override disambiguates conflicting harness variables in nested shells.
        let disambiguated = resolve_caller_session_identity(environment(&[
            ("CODEX_THREAD_ID", "t-1"),
            ("CLAUDE_CODE_SESSION_ID", "c-1"),
            (FALLBACK_SESSION_ID_ENV, "override-session"),
        ]))
        .expect("SWITCHBOARD_SESSION_ID overrides nested harnesses");
        assert_eq!(
            disambiguated.source,
            SessionIdentitySource::SwitchboardOverride
        );
        assert_eq!(disambiguated.session_id, "override-session");

        // Explicit override also wins over a single inherited harness variable.
        let single_override = resolve_caller_session_identity(environment(&[
            ("CODEX_THREAD_ID", "t-1"),
            (FALLBACK_SESSION_ID_ENV, "override-session"),
        ]))
        .expect("SWITCHBOARD_SESSION_ID overrides single harness");
        assert_eq!(
            single_override.source,
            SessionIdentitySource::SwitchboardOverride
        );
        assert_eq!(single_override.session_id, "override-session");

        // Empty or whitespace-only SWITCHBOARD_SESSION_ID counts as absent and falls back to harness auto-detection.
        for blank in ["", "   ", "\t\n"] {
            let blank_override = resolve_caller_session_identity(environment(&[
                (FALLBACK_SESSION_ID_ENV, blank),
                ("ANTIGRAVITY_CONVERSATION_ID", "agy-2"),
            ]))
            .expect("blank SWITCHBOARD_SESSION_ID ignored");
            assert_eq!(
                blank_override.source.environment_variable(),
                "ANTIGRAVITY_CONVERSATION_ID"
            );
            assert_eq!(blank_override.session_id, "agy-2");
        }
    }

    #[cfg(unix)]
    #[test]
    fn non_unicode_switchboard_session_id_still_reports_not_unicode() {
        use std::os::unix::ffi::OsStringExt;
        let bad = OsString::from_vec(vec![0xff, 0xfe]);
        let result = resolve_caller_session_identity(|name| {
            (name == FALLBACK_SESSION_ID_ENV).then(|| bad.clone())
        });
        assert_eq!(
            result,
            Err(CurrentSessionIdentityError::NotUnicode {
                variable: FALLBACK_SESSION_ID_ENV,
            })
        );
    }

    #[test]
    fn harness_only_errors_never_recommend_switchboard_session_id() {
        let missing = CurrentSessionIdentityError::Missing.harness_only_message();
        assert!(
            !missing.contains("SWITCHBOARD_SESSION_ID"),
            "harness-only missing error must not mention SWITCHBOARD_SESSION_ID: {missing}"
        );
        for required in [
            "CODEX_THREAD_ID",
            "CLAUDE_CODE_SESSION_ID",
            "CURSOR_CONVERSATION_ID",
            "ANTIGRAVITY_CONVERSATION_ID",
            "--from",
            "SessionRef",
        ] {
            assert!(
                missing.contains(required),
                "harness-only missing error omits {required}: {missing}"
            );
        }

        let ambiguous = CurrentSessionIdentityError::Ambiguous {
            variables: vec!["CODEX_THREAD_ID", "CLAUDE_CODE_SESSION_ID"],
        }
        .harness_only_message();
        assert!(
            !ambiguous.contains("SWITCHBOARD_SESSION_ID"),
            "harness-only ambiguous error must not mention SWITCHBOARD_SESSION_ID: {ambiguous}"
        );
        assert!(ambiguous.contains("--from") && ambiguous.contains("SessionRef"));
    }

    #[test]
    fn missing_and_ambiguous_errors_name_recovery_env_vars_and_whoami() {
        let missing = CurrentSessionIdentityError::Missing.to_string();
        for required in [
            "SWITCHBOARD_SESSION_ID",
            "CODEX_THREAD_ID",
            "CLAUDE_CODE_SESSION_ID",
            "CURSOR_CONVERSATION_ID",
            "ANTIGRAVITY_CONVERSATION_ID",
            "agent-collaboration whoami",
        ] {
            assert!(
                missing.contains(required),
                "missing error omits {required}: {missing}"
            );
        }

        let ambiguous = CurrentSessionIdentityError::Ambiguous {
            variables: vec!["CODEX_THREAD_ID", "CLAUDE_CODE_SESSION_ID"],
        }
        .to_string();
        for required in [
            "CODEX_THREAD_ID",
            "CLAUDE_CODE_SESSION_ID",
            "SWITCHBOARD_SESSION_ID",
            "agent-collaboration whoami",
        ] {
            assert!(
                ambiguous.contains(required),
                "ambiguous error omits {required}: {ambiguous}"
            );
        }
    }
}
