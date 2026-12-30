use super::{
    ChildRun, CommandAction, CommandEvent, CommandReceipt, CommandResponse, PERSON, PromptSettings,
    ReceiptAction, SESSION, SessionCommandPort, SessionLogEventPayload, SessionLogKey, abort_at,
    ask, command, durability_lines, queue_waits, request_id, save_cuts, sha256_hex, stage, text,
    write_forced,
};
impl ChildRun<'_> {
    /// Aborts at `cut` when it is the kill point the parent asked for.
    pub(super) fn cut(&self, cut: &str) {
        if self.kill_at == cut {
            abort_at(cut);
        }
    }

    pub(super) async fn submit(&self, number: u64, action: CommandAction) -> CommandResponse {
        self.service
            .submit_command(self.sender, command(self.address, number, action))
            .await
    }

    pub(super) async fn play(&self, scenario: &str) {
        let (service, sender, address) = (self.service, self.sender, self.address);
        match scenario {
            "auto" => {
                save_cuts::open_save(save_cuts::CLAIM_SAVE);
                let action = CommandAction::AutoPrompt {
                    parts: text("first"),
                    settings: PromptSettings::unchanged(),
                };
                self.submit(1, action).await;
            }
            "queue" => {
                queue_waits(service, sender, address).await;
            }
            "delete" => {
                let version = queue_waits(service, sender, address).await;
                self.cut("BeforeChange");
                let action = CommandAction::DeleteQueued {
                    target_request_id: request_id(1),
                    expected_version: version,
                };
                self.submit(2, action).await;
            }
            "pullback" => {
                let version = queue_waits(service, sender, address).await;
                save_cuts::open_save(save_cuts::PULL_BACK_SAVE);
                let action = CommandAction::PullBackQueued {
                    target_request_id: request_id(1),
                    expected_version: version,
                };
                self.submit(2, action).await;
            }
            // The kill comes in or right after the startup repair; nothing is asked of the owner.
            "repair" => {}
            "ask" => {
                ask(service, sender, address).await;
                self.cut("AfterQuestions");
            }
            "pending" => self.pending().await,
            "durable" => self.durable().await,
            "rename" => {
                let action = CommandAction::RenameSession {
                    title: "Release prep".into(),
                };
                self.submit(1, action).await;
            }
            "fork" => {
                save_cuts::open_save(save_cuts::CLAIM_SAVE);
                let action = CommandAction::ForkSession { cut_item_id: None };
                self.submit(1, action).await;
            }
            "stage" => stage(service, sender, address).await,
            other => panic!("unknown scenario {other}"),
        }
    }

    /// A receipt queued behind the running turn and confirmed, then a second receipt handed to
    /// the writer and never run: the abort comes before this thread yields, so the writer's
    /// task never takes it up.
    pub(super) async fn pending(&self) {
        queue_waits(self.service, self.sender, self.address).await;
        let pending = self.writer.new_command_event(
            request_id(2).as_str(),
            SessionLogEventPayload::Command {
                command: CommandEvent::Received {
                    receipt: CommandReceipt {
                        sender: PERSON.parse().expect("person"),
                        content_sha256: sha256_hex(b"never saved"),
                        action: ReceiptAction::ResumeQueue,
                    },
                },
            },
        );
        let _pending = self
            .writer
            .submit_events(
                SessionLogKey::new(format!("service/endpoint/{SESSION}")),
                None,
                vec![pending],
            )
            .expect("handed to the writer");
        self.cut("PendingSave");
    }

    /// V36: a receipt queued behind the running turn and confirmed, so its commit completed;
    /// then the settings of the very connection that committed it, read on it at once and
    /// forced beside the marker before the kill.
    pub(super) async fn durable(&self) {
        queue_waits(self.service, self.sender, self.address).await;
        let after_commit = self
            .writer
            .live_durability()
            .await
            .expect("the writer connection's settings");
        write_forced(
            "COMMAND_CHILD_POST_COMMIT",
            &durability_lines(&after_commit),
        );
        self.cut("AfterCommittedSave");
    }
}
