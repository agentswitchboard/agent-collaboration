#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Parses the approval CLI grammar into the same argument types `/mcp/coordination`
//! advertises. Every value is checked by those types' own decoders, so the CLI accepts exactly
//! what the MCP tools accept: a parent answer is one offered option or a question's answer,
//! never an unproven-call decision.

use clap::{ArgGroup, Args, Parser, Subcommand};
use collaboration_client::switchboard_coordination_ports::approval_tools::{
    ApprovalDecideArguments, ApprovalListArguments, ApprovalPassOnArguments, ApprovalReadArguments,
    ApprovalToolRefusal, SessionId,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "agent-collaboration approval",
    bin_name = "agent-collaboration approval",
    arg_required_else_help = true
)]
pub(super) struct ApprovalArguments {
    #[command(subcommand)]
    pub(super) operation: ApprovalCommand,
    #[arg(long, global = true)]
    pub(super) json: bool,
    #[arg(long, global = true)]
    pub(super) service_directory: Option<PathBuf>,
}

#[derive(Subcommand)]
pub(super) enum ApprovalCommand {
    /// One page of the approval requests routed to this session.
    List {
        #[arg(long)]
        cursor: Option<String>,
    },
    /// One approval request routed to this session.
    Read { request_id: String },
    /// Answers one approval request with an offered option or a question's answer.
    Decide(DecideArgs),
    /// Passes one approval request up to this session's parent, or to people.
    PassOn {
        request_id: String,
        #[arg(long)]
        operation_id: Option<String>,
    },
}

#[derive(Args)]
#[command(group(
    ArgGroup::new("answer")
        .required(true)
        .args(["option", "question_json", "decline_question"])
))]
pub(super) struct DecideArgs {
    request_id: String,
    /// The offered option's number.
    #[arg(long)]
    option: Option<u32>,
    /// A question's answer as JSON, for example `{"kind":"answered","fields":[...]}`.
    #[arg(long, value_name = "JSON")]
    question_json: Option<String>,
    /// Declines the question.
    #[arg(long)]
    decline_question: bool,
    #[arg(long)]
    operation_id: Option<String>,
}

/// One parsed call, ready to send.
pub(super) enum ApprovalCall {
    List(ApprovalListArguments),
    Read(ApprovalReadArguments),
    Decide(ApprovalDecideArguments),
    PassOn(ApprovalPassOnArguments),
}

impl ApprovalCommand {
    /// The call with the caller's reported session, decoded by the MCP argument types.
    pub(super) fn prepare(
        self,
        caller: Option<SessionId>,
    ) -> Result<ApprovalCall, ApprovalToolRefusal> {
        let caller = json!(caller);
        Ok(match self {
            Self::List { cursor } => ApprovalCall::List(decode(json!({
                "callerSessionId": caller, "cursor": cursor,
            }))?),
            Self::Read { request_id } => ApprovalCall::Read(decode(json!({
                "callerSessionId": caller, "requestId": request_id,
            }))?),
            Self::Decide(args) => {
                let answer = args.answer()?;
                ApprovalCall::Decide(decode(json!({
                    "callerSessionId": caller,
                    "requestId": args.request_id,
                    "answer": answer,
                    "operationId": args.operation_id,
                }))?)
            }
            Self::PassOn {
                request_id,
                operation_id,
            } => ApprovalCall::PassOn(decode(json!({
                "callerSessionId": caller,
                "requestId": request_id,
                "operationId": operation_id,
            }))?),
        })
    }
}

impl DecideArgs {
    fn answer(&self) -> Result<Value, ApprovalToolRefusal> {
        if let Some(option_id) = self.option {
            return Ok(json!({"kind": "approval", "optionId": option_id}));
        }
        if let Some(text) = &self.question_json {
            let answer: Value =
                serde_json::from_str(text).map_err(|_| ApprovalToolRefusal::InvalidArguments)?;
            return Ok(json!({"kind": "question", "answer": answer}));
        }
        if self.decline_question {
            return Ok(json!({"kind": "question", "answer": {"kind": "declined"}}));
        }
        Err(ApprovalToolRefusal::InvalidArguments)
    }
}

/// Absent optional fields are dropped so the argument types see them as omitted.
fn decode<Arguments: DeserializeOwned>(mut value: Value) -> Result<Arguments, ApprovalToolRefusal> {
    if let Some(fields) = value.as_object_mut() {
        fields.retain(|name, field| name == "callerSessionId" || !field.is_null());
    }
    serde_json::from_value(value).map_err(|_| ApprovalToolRefusal::InvalidArguments)
}
