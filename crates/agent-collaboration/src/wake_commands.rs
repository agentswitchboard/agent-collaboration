#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Runs one wake tool on the Router's coordination socket.
use crate::{
    current_session_identity::{CurrentSessionIdentityError, read_caller_session_identity},
    endpoint_commands::resolve_directory,
};
use collaboration_client::switchboard_coordination_ports::wake_tools::{
    FirstFireAnswer, SessionId, WakeAnswer, WakeToolRefusal, WakeToolResult, first_fire_text,
    wake_answer_text,
};
use collaboration_client::{
    ClientError, CollaborationClient, central_tool_port::MessageCallerRefusal,
};
use std::{ffi::OsString, io::Write};

#[path = "wake_command_arguments.rs"]
mod wake_command_arguments;
use wake_command_arguments::{WakeArguments, WakeCall};

pub fn is_wake_command(arguments: &[OsString]) -> bool {
    arguments.first().is_some_and(|group| group == "wake")
}

pub fn run_wake_command(arguments: Vec<OsString>) -> i32 {
    let args =
        match crate::automation_argument_feedback::parse_arguments::<WakeArguments>(arguments) {
            Ok(args) => args,
            Err(exit) => return exit,
        };
    let call = match caller().and_then(|caller| args.operation.prepare(Some(caller))) {
        Ok(call) => call,
        Err(refusal) => return report_refusal(refusal, args.json, 2),
    };
    let Ok(directory) = resolve_directory(args.service_directory) else {
        return report_refusal(WakeToolRefusal::InvalidArguments, args.json, 2);
    };
    let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return report_refusal(WakeToolRefusal::TransportUnavailable, args.json, 3);
    };
    let result = runtime.block_on(async {
        let client = crate::caller_token::connect_as_caller(&directory).await?;
        call.execute(&client).await
    });
    match result {
        Ok(WakeCommandAnswer::Command(result)) => {
            report(&result, args.json, 3, || wake_answer_text(&result))
        }
        Ok(WakeCommandAnswer::Wait(result)) => {
            report(&result, args.json, 3, || first_fire_text(&result))
        }
        Err(_) => report_refusal(WakeToolRefusal::TransportUnavailable, args.json, 3),
    }
}

fn caller() -> Result<SessionId, WakeToolRefusal> {
    let identity = read_caller_session_identity().map_err(|error| match error {
        CurrentSessionIdentityError::Missing => {
            WakeToolRefusal::Caller(MessageCallerRefusal::CallerRequired)
        }
        CurrentSessionIdentityError::Ambiguous { .. }
        | CurrentSessionIdentityError::NotUnicode { .. }
        | CurrentSessionIdentityError::OverrideWithoutEndpoint => WakeToolRefusal::InvalidCaller,
    })?;
    identity
        .session_id
        .parse()
        .map_err(|_| WakeToolRefusal::InvalidCaller)
}

enum WakeCommandAnswer {
    Command(WakeToolResult<WakeAnswer>),
    Wait(WakeToolResult<FirstFireAnswer>),
}

impl WakeCall {
    async fn execute(self, client: &CollaborationClient) -> Result<WakeCommandAnswer, ClientError> {
        match self {
            Self::Send(args) => client.wake_send(args).await.map(WakeCommandAnswer::Command),
            Self::List(args) => client.wake_list(args).await.map(WakeCommandAnswer::Command),
            Self::Show(args) => client.wake_show(args).await.map(WakeCommandAnswer::Command),
            Self::Cancel(args) => client
                .wake_cancel(args)
                .await
                .map(WakeCommandAnswer::Command),
            Self::Pause(args) => client
                .wake_pause(args)
                .await
                .map(WakeCommandAnswer::Command),
            Self::Resume(args) => client
                .wake_resume(args)
                .await
                .map(WakeCommandAnswer::Command),
            Self::DeliveryList(args) => client
                .wake_delivery_list(args)
                .await
                .map(WakeCommandAnswer::Command),
            Self::DeliveryShow(args) => client
                .wake_delivery_show(args)
                .await
                .map(WakeCommandAnswer::Command),
            Self::DeliveryReconcile(args) => client
                .wake_delivery_reconcile(args)
                .await
                .map(WakeCommandAnswer::Command),
            Self::DeliveryDiscard(args) => client
                .wake_delivery_discard(args)
                .await
                .map(WakeCommandAnswer::Command),
            Self::RetryDelivery(args) => client
                .wake_retry_delivery(args)
                .await
                .map(WakeCommandAnswer::Command),
            Self::DiscardDelivery(args) => client
                .wake_discard_delivery(args)
                .await
                .map(WakeCommandAnswer::Command),
            Self::OperationShow(args) => client
                .wake_operation_show(args)
                .await
                .map(WakeCommandAnswer::Command),
            Self::WaitFirstFire(args) => client
                .wake_wait_first_fire(args)
                .await
                .map(WakeCommandAnswer::Wait),
        }
    }
}

fn report_refusal(refusal: WakeToolRefusal, json: bool, exit: i32) -> i32 {
    let result = WakeToolResult::<WakeAnswer>::Refused(refusal);
    report(&result, json, exit, || wake_answer_text(&result))
}

fn report<Answer: serde::Serialize>(
    result: &WakeToolResult<Answer>,
    json: bool,
    failure_exit: i32,
    text: impl FnOnce() -> String,
) -> i32 {
    let mut stdout = std::io::stdout().lock();
    let printed = if json {
        serde_json::to_writer(&mut stdout, result).is_ok() && writeln!(stdout).is_ok()
    } else {
        writeln!(stdout, "{}", text()).is_ok()
    };
    if !printed {
        return 5;
    }
    match result {
        WakeToolResult::Returned(_) => 0,
        WakeToolResult::Refused(_) => failure_exit,
    }
}

#[cfg(test)]
#[path = "wake_commands_test.rs"]
mod tests;
