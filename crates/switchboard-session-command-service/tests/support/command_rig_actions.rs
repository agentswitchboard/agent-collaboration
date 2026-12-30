use super::*;
impl Rig {
    /// A command for `session` under `request_id`, admissible for an hour.
    pub fn command(
        &self,
        session: &TestSession,
        request_id: &RequestId,
        action: CommandAction,
    ) -> CommandRequest {
        CommandRequest {
            side_lease_id: None,
            address: session.address.clone(),
            read_version: ReadContractVersion::SERVED,
            request_id: request_id.clone(),
            display_alias: Some(format!("row-{request_id}")),
            sender_sequence: None,
            expires_at_ms: self.now_ms() + REQUEST_LIFETIME_MS,
            action,
        }
    }

    pub async fn submit(
        &self,
        principal: &VerifiedReadPrincipal,
        request: CommandRequest,
    ) -> CommandResponse {
        self.service.submit_command(principal, request).await
    }

    /// The ending of a command the owner decided; anything else fails the test.
    pub async fn ending(
        &self,
        principal: &VerifiedReadPrincipal,
        request: CommandRequest,
    ) -> CommandEnding {
        match self.submit(principal, request).await {
            CommandResponse::Answered { ending, .. } => ending,
            other => panic!("expected an answer, got {other:?}"),
        }
    }

    pub async fn status(
        &self,
        principal: &VerifiedReadPrincipal,
        session: &TestSession,
        request_id: &RequestId,
    ) -> RequestStatusResponse {
        self.service
            .query_request_status(
                principal,
                RequestStatusRequest {
                    address: session.address.clone(),
                    read_version: ReadContractVersion::SERVED,
                    request_id: request_id.clone(),
                },
            )
            .await
    }

    /// The status outcome; a refusal fails the test.
    pub async fn outcome(
        &self,
        principal: &VerifiedReadPrincipal,
        session: &TestSession,
        request_id: &RequestId,
    ) -> RequestStatusOutcome {
        match self.status(principal, session, request_id).await {
            RequestStatusResponse::Answered { outcome, .. } => outcome,
            other => panic!("expected a status answer, got {other:?}"),
        }
    }

    pub async fn waiting(&self, session: &TestSession) -> Vec<WaitingEntry> {
        self.writer
            .waiting_prompts(&session.key)
            .await
            .expect("waiting")
            .entries
    }

    pub async fn rebuilt(&self, session: &TestSession) -> Vec<WaitingEntry> {
        self.writer
            .rebuild_waiting_prompts_from_log(&session.key)
            .await
            .expect("rebuilt")
    }

    /// The session's newest saved event number.
    pub async fn newest(&self, session: &TestSession) -> u64 {
        self.writer
            .head(&session.key)
            .await
            .expect("head")
            .expect("session")
            .newest_event_number
    }

    /// The idle state a screen showing the session now would name (R64).
    pub async fn idle_state(&self, session: &TestSession) -> ExpectedIdleState {
        let (head, last_turn) = self
            .writer
            .current_idle_head(&session.key)
            .await
            .expect("idle head")
            .expect("session");
        ExpectedIdleState {
            history_id: head.history_id.as_str().parse().expect("history id"),
            last_event_number: head.newest_event_number,
            last_turn_id: last_turn.map(|turn| turn.as_str().parse().expect("turn id")),
            issued_at_ms: self.now_ms(),
        }
    }

    /// Every row in the log's events table, read through a second connection.
    pub async fn event_rows(&self) -> i64 {
        count_rows(&self.path, "SELECT COUNT(*) FROM session_events").await
    }

    /// The running turn ends at the agent and the hub tells the command owner.
    pub async fn end_turn(&self, session: &TestSession) -> TurnId {
        let turn = self.agent.end_turn().expect("a turn was running");
        self.service.turn_ended(&session.key, &turn).await;
        turn
    }
}
