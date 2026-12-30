#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Parses the wake CLI grammar into the same argument types MCP advertises.

use clap::{Args, Parser, Subcommand};
use collaboration_client::switchboard_coordination_ports::wake_tools::{
    SessionId, WakeDeliveryListArguments, WakeDeliveryShowArguments, WakeDeliveryWriteArguments,
    WakeLifecycleArguments, WakeListArguments, WakeOperationShowArguments, WakeSendArguments,
    WakeShowArguments, WakeToolRefusal, WakeWaitFirstFireArguments,
};
use serde::de::DeserializeOwned;
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "agent-collaboration wake",
    bin_name = "agent-collaboration wake",
    arg_required_else_help = true
)]
pub(super) struct WakeArguments {
    #[command(subcommand)]
    pub(super) operation: WakeCommand,
    #[arg(long, global = true)]
    pub(super) json: bool,
    #[arg(long, global = true)]
    pub(super) service_directory: Option<PathBuf>,
}

#[derive(Subcommand)]
pub(super) enum WakeCommand {
    Send(SendArgs),
    List(ListArgs),
    Show(WakeKey),
    Cancel(LifecycleArgs),
    Pause(LifecycleArgs),
    Resume(LifecycleArgs),
    #[command(subcommand)]
    Delivery(DeliveryCommand),
    /// Retry the latest retired delivery of a wake you created.
    RetryDelivery(DeliveryWriteArgs),
    /// Discard a retired delivery of a wake you created.
    DiscardDelivery(DeliveryWriteArgs),
    #[command(subcommand)]
    Operation(OperationCommand),
    WaitFirstFire(WaitArgs),
}

#[derive(Subcommand)]
pub(super) enum DeliveryCommand {
    List(DeliveryListArgs),
    Show(DeliveryKey),
    Reconcile(DeliveryWriteArgs),
    Discard(DeliveryWriteArgs),
}

#[derive(Subcommand)]
pub(super) enum OperationCommand {
    Show {
        #[arg(long)]
        operation_id: String,
    },
}

#[derive(Args)]
pub(super) struct SendArgs {
    #[arg(long, value_name = "PAIR_JSON")]
    target: String,
    #[arg(long, value_name = "JSON")]
    timing: String,
    #[arg(long, value_name = "JSON")]
    expiry: String,
    #[arg(long)]
    text: String,
    #[arg(long)]
    delivery_mode: String,
    #[arg(long)]
    on_existing: String,
    #[arg(long)]
    operation_id: Option<String>,
    #[arg(long)]
    generation_guard: Option<String>,
}

#[derive(Args)]
pub(super) struct ListArgs {
    #[arg(long)]
    state: Option<String>,
    #[arg(long, value_name = "PAIR_JSON")]
    target: Option<String>,
    #[arg(long)]
    limit: Option<u16>,
    #[arg(long)]
    after_wake_id: Option<String>,
}

#[derive(Args)]
pub(super) struct WakeKey {
    #[arg(long)]
    wake_id: String,
}

#[derive(Args)]
pub(super) struct LifecycleArgs {
    #[command(flatten)]
    wake: WakeKey,
    #[arg(long)]
    operation_id: Option<String>,
    #[arg(long)]
    expected_change_id: Option<String>,
}

#[derive(Args)]
pub(super) struct DeliveryListArgs {
    #[command(flatten)]
    wake: WakeKey,
    #[arg(long)]
    limit: Option<u16>,
    #[arg(long)]
    after_delivery_id: Option<String>,
}

#[derive(Args)]
pub(super) struct DeliveryKey {
    #[arg(long)]
    delivery_id: String,
}

#[derive(Args)]
pub(super) struct DeliveryWriteArgs {
    #[command(flatten)]
    delivery: DeliveryKey,
    #[arg(long)]
    operation_id: Option<String>,
}

#[derive(Args)]
pub(super) struct WaitArgs {
    #[command(flatten)]
    wake: WakeKey,
    #[arg(long)]
    timeout_seconds: Option<u16>,
    #[arg(long)]
    cursor: Option<String>,
}

pub(super) enum WakeCall {
    Send(WakeSendArguments),
    List(WakeListArguments),
    Show(WakeShowArguments),
    Cancel(WakeLifecycleArguments),
    Pause(WakeLifecycleArguments),
    Resume(WakeLifecycleArguments),
    DeliveryList(WakeDeliveryListArguments),
    DeliveryShow(WakeDeliveryShowArguments),
    DeliveryReconcile(WakeDeliveryWriteArguments),
    DeliveryDiscard(WakeDeliveryWriteArguments),
    RetryDelivery(WakeDeliveryWriteArguments),
    DiscardDelivery(WakeDeliveryWriteArguments),
    OperationShow(WakeOperationShowArguments),
    WaitFirstFire(WakeWaitFirstFireArguments),
}

impl WakeCommand {
    pub(super) fn prepare(
        self,
        caller_session_id: Option<SessionId>,
    ) -> Result<WakeCall, WakeToolRefusal> {
        Ok(match self {
            Self::Send(args) => WakeCall::Send(WakeSendArguments {
                caller_session_id,
                operation_id: optional_word(args.operation_id)?,
                target: parse_json(&args.target)?,
                timing: parse_json(&args.timing)?,
                expiry: parse_json(&args.expiry)?,
                text: word(args.text)?,
                delivery_mode: word(args.delivery_mode)?,
                generation_guard: optional_word(args.generation_guard)?,
                on_existing: word(args.on_existing)?,
            }),
            Self::List(args) => WakeCall::List(WakeListArguments {
                caller_session_id,
                state: optional_word(args.state)?,
                target: args.target.as_deref().map(parse_json).transpose()?,
                limit: optional_number(args.limit)?,
                after_wake_id: optional_word(args.after_wake_id)?,
            }),
            Self::Show(key) => WakeCall::Show(WakeShowArguments {
                caller_session_id,
                wake_id: word(key.wake_id)?,
            }),
            Self::Cancel(args) => WakeCall::Cancel(args.prepare(caller_session_id)?),
            Self::Pause(args) => WakeCall::Pause(args.prepare(caller_session_id)?),
            Self::Resume(args) => WakeCall::Resume(args.prepare(caller_session_id)?),
            Self::Delivery(DeliveryCommand::List(args)) => {
                WakeCall::DeliveryList(WakeDeliveryListArguments {
                    caller_session_id,
                    wake_id: word(args.wake.wake_id)?,
                    limit: optional_number(args.limit)?,
                    after_delivery_id: optional_word(args.after_delivery_id)?,
                })
            }
            Self::Delivery(DeliveryCommand::Show(key)) => {
                WakeCall::DeliveryShow(WakeDeliveryShowArguments {
                    caller_session_id,
                    delivery_id: word(key.delivery_id)?,
                })
            }
            Self::Delivery(DeliveryCommand::Reconcile(args)) => {
                WakeCall::DeliveryReconcile(args.prepare(caller_session_id)?)
            }
            Self::Delivery(DeliveryCommand::Discard(args)) => {
                WakeCall::DeliveryDiscard(args.prepare(caller_session_id)?)
            }
            Self::RetryDelivery(args) => WakeCall::RetryDelivery(args.prepare(caller_session_id)?),
            Self::DiscardDelivery(args) => {
                WakeCall::DiscardDelivery(args.prepare(caller_session_id)?)
            }
            Self::Operation(OperationCommand::Show { operation_id }) => {
                WakeCall::OperationShow(WakeOperationShowArguments {
                    caller_session_id,
                    operation_id: word(operation_id)?,
                })
            }
            Self::WaitFirstFire(args) => WakeCall::WaitFirstFire(WakeWaitFirstFireArguments {
                caller_session_id,
                wake_id: word(args.wake.wake_id)?,
                timeout_seconds: optional_number(args.timeout_seconds)?,
                cursor: optional_word(args.cursor)?,
            }),
        })
    }
}

impl LifecycleArgs {
    fn prepare(
        self,
        caller_session_id: Option<SessionId>,
    ) -> Result<WakeLifecycleArguments, WakeToolRefusal> {
        Ok(WakeLifecycleArguments {
            caller_session_id,
            operation_id: optional_word(self.operation_id)?,
            wake_id: word(self.wake.wake_id)?,
            expected_change_id: optional_word(self.expected_change_id)?,
        })
    }
}

impl DeliveryWriteArgs {
    fn prepare(
        self,
        caller_session_id: Option<SessionId>,
    ) -> Result<WakeDeliveryWriteArguments, WakeToolRefusal> {
        Ok(WakeDeliveryWriteArguments {
            caller_session_id,
            operation_id: optional_word(self.operation_id)?,
            delivery_id: word(self.delivery.delivery_id)?,
        })
    }
}

fn parse_json<T: DeserializeOwned>(text: &str) -> Result<T, WakeToolRefusal> {
    serde_json::from_str(text).map_err(|_| WakeToolRefusal::InvalidArguments)
}

fn word<T: DeserializeOwned>(text: String) -> Result<T, WakeToolRefusal> {
    serde_json::from_value(serde_json::Value::String(text))
        .map_err(|_| WakeToolRefusal::InvalidArguments)
}

fn optional_word<T: DeserializeOwned>(text: Option<String>) -> Result<Option<T>, WakeToolRefusal> {
    text.map(word).transpose()
}

fn optional_number<T: Default + TryFrom<u16>>(number: Option<u16>) -> Result<T, WakeToolRefusal> {
    number
        .map(T::try_from)
        .transpose()
        .map(Option::unwrap_or_default)
        .map_err(|_| WakeToolRefusal::InvalidArguments)
}
