//! Bound native requests before turn submission and classify admission failures.
use super::{
    Attempt, Connection, Error, Future, Op, Read, Refusal, Status, Value, json, missing_not_loaded,
    require_schedulable, thread_status, timeout_at,
};

impl Attempt<'_> {
    pub(super) async fn before_start<T>(
        &self,
        operation: impl Future<Output = Result<T, Error>>,
    ) -> Result<T, Error> {
        if self.clock.monotonic_now() >= self.deadline {
            return Err(Error::OutcomeUnknown);
        }
        tokio::select! {
            biased;
            () = self.retired.cancelled() => Err(Error::OutcomeUnknown),
            result = timeout_at(self.clock, self.deadline, operation) => result.unwrap_or(Err(Error::OutcomeUnknown)),
        }
    }

    /// Why a thread that cannot have its tools now is not started: it has been closed meanwhile,
    /// or this Host can give no thread tools, or a later try can succeed.
    pub(super) async fn refusal_without_tools(&self, error: &std::io::Error) -> Refusal {
        tracing::warn!(thread = self.thread, %error, "a scheduled thread cannot have its tools");
        if let Err(refusal) =
            require_schedulable(self.holder, self.thread, self.clock, self.deadline).await
        {
            return refusal;
        }
        if error.kind() == std::io::ErrorKind::Unsupported {
            Refusal::SessionBlocked
        } else {
            Refusal::InternalFault
        }
    }

    pub(super) async fn request(
        &self,
        connection: &mut Connection,
        op: Op,
        params: Value,
    ) -> Result<Value, Error> {
        self.before_start(connection.request_validated(self.schemas, op, params))
            .await
    }

    pub(super) async fn read(&self, connection: &mut Connection) -> Read {
        let params = json!({"threadId":self.thread,"includeTurns":false});
        match self.request(connection, Op::ReadThread, params).await {
            Ok(response) => match thread_status(&response, self.thread) {
                Some(Status::Idle) => Read::Idle,
                Some(Status::Active) => Read::Active,
                Some(Status::NotLoaded) => Read::NotLoaded,
                Some(Status::Other) => Read::Other,
                None => Read::InvalidResponse,
            },
            Err(Error::Rejected { code }) => {
                if missing_not_loaded(code, connection.take_last_rejection().as_ref(), self.thread)
                {
                    Read::MissingNotLoaded
                } else {
                    Read::Rejected
                }
            }
            Err(_) => Read::TransportUnavailable,
        }
    }
}
