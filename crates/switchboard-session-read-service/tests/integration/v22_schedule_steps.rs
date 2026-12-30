use super::*;

impl Schedule {
    pub(super) async fn act(&mut self, step: Step) {
        match step {
            Step::Save => {
                self.save_finished("saved").await;
            }
            Step::Correct(pick) => {
                if self.finished.is_empty() {
                    self.save_finished("saved").await;
                }
                let (id, place) = self.finished[usize::from(pick) % self.finished.len()].clone();
                self.correct(&id, place).await;
            }
            Step::Draft => self.draft(),
            Step::Pin => {
                self.take_pin().await;
            }
            Step::Reread(pick) => self.reread(pick).await,
            Step::Follow(pick) => self.follow(pick).await,
            Step::SaveDuringJoin(pick) => self.save_during_join(pick).await,
            Step::Baseline => self.baseline().await,
            Step::OlderBaseline(pick) => self.older_baseline(pick).await,
            Step::ResumeApplied(pick, applied) => self.resume_applied(pick, applied).await,
            Step::FinishDraft => self.finish_draft().await,
            Step::ReplaceHistory => self.replace_history().await,
            Step::Restart => self.restart().await,
        }
    }

    /// Rereads a held pin, then walks a live pin's page by its cursor.
    async fn reread(&mut self, pick: u8) {
        let index = self.pick_pin(pick).await;
        self.check_reread(index).await;
        self.cursor_walk(pick).await;
    }

    /// A held pin of the current run and history with at least two items, so a page smaller than
    /// it has a real older cursor; one is taken when none is held.
    async fn live_pin_with_two_items(&mut self, pick: u8) -> usize {
        let live: Vec<usize> = (0..self.pins.len())
            .filter(|index| {
                let held = &self.pins[*index];
                !held.pin_gone && !held.history_replaced && held.page.items.len() >= 2
            })
            .collect();
        if !live.is_empty() {
            return live[usize::from(pick) % live.len()];
        }
        while self.model.as_of(self.model.head()).len() < 2 {
            self.save_finished("saved").await;
        }
        self.take_pin().await
    }

    /// Walks a live pin's page a few items at a time by its older cursor, asking for every page
    /// twice: each answer repeats exactly, at least one real cursor is followed, and the walk
    /// together is the pin's page and the model as of its event.
    async fn cursor_walk(&mut self, pick: u8) {
        let index = self.live_pin_with_two_items(pick).await;
        let held = &self.pins[index];
        let connection = held.connection.as_ref().expect("a live pin's connection");
        let size = 1 + usize::from(pick) % (held.page.items.len() - 1);
        let request = |before: ItemOrder| PageRequest {
            side_lease_id: None,
            address: self.session.address.clone(),
            selector: PageSelector::OlderThan {
                pin_id: held.page.pin_id.clone(),
                before,
            },
            limit: limit(u32::try_from(size).expect("size")),
            max_bytes: limit(1 << 22),
            read_version: ReadContractVersion::SERVED,
        };
        let mut before = ItemOrder::from(u64::MAX >> 1);
        let mut walked: Vec<Item> = Vec::new();
        let mut cursors = 0;
        for _ in 0..=held.page.items.len() {
            let first = body_of(connection.page(&self.reader, request(before)).await);
            let again = body_of(connection.page(&self.reader, request(before)).await);
            assert_eq!(
                again, first,
                "the same cursor under the same pin reads the same page"
            );
            assert_eq!(first.as_of, held.page.as_of);
            assert!(first.items.len() <= size, "a page keeps to its limit");
            // Each older page goes before what was walked so far.
            let mut older = first.items;
            older.append(&mut walked);
            walked = older;
            match first.older {
                PageEdge::More { from } => {
                    before = from;
                    cursors += 1;
                }
                PageEdge::Exhausted => break,
            }
        }
        assert!(
            cursors >= 1,
            "a page of {size} under {} items has a real cursor",
            held.page.items.len()
        );
        assert_eq!(walked, held.page.items, "the walk is the pin's page");
        assert!(
            walked
                .windows(2)
                .any(|pair| pair[1].order.get() > pair[0].order.get() + 1),
            "the cursor walk crossed a gap in the saved places"
        );
        assert_eq!(
            page_view(&walked),
            self.model.as_of(held.page.as_of.get()),
            "and the model as of its event"
        );
        self.reach.cursor_walks += 1;
    }

    /// Rereads a held pin by its standing: gone after a restart, of a replaced history, or the
    /// same page again.
    async fn check_reread(&mut self, index: usize) {
        let held = &self.pins[index];
        let fresh;
        let connection = match &held.connection {
            Some(connection) => connection,
            None => {
                fresh = self.rig().connect();
                &fresh
            }
        };
        let reply = older_page_reply(connection, &self.reader, &self.session, &held.page).await;
        let start_again = |reason| SessionCallResponse::Ending {
            ending: SessionReadEnding::Authorized {
                ending: AuthorizedSessionEnding::StartAgain {
                    address: self.session.address.clone(),
                    reason,
                },
            },
        };
        if held.pin_gone {
            // Pins are memory-only: one from an ended run is gone, whatever its history.
            assert_eq!(reply, start_again(StartAgainReason::PinExpired));
            self.reach.gone_pin_after_restart += 1;
        } else if held.history_replaced {
            assert_eq!(reply, start_again(StartAgainReason::HistoryReplaced));
            self.reach.stale_reread_after_replacement += 1;
        } else {
            let again = body_of(reply);
            assert_eq!(again.as_of, held.page.as_of);
            assert_eq!(
                again.items, held.page.items,
                "the same pin reads the same page"
            );
        }
    }

    async fn follow(&mut self, pick: u8) {
        let index = self.pick_pin(pick).await;
        self.check_follow(index).await;
    }

    /// Follows from a held pin's saved position by its standing: a replaced history starts
    /// again; otherwise exactly the model's later events come, whether or not the pin itself
    /// outlived a restart.
    async fn check_follow(&mut self, index: usize) {
        let mut follow = self.follow_pin(index, self.after_pin(index)).await;
        if self.pins[index].history_replaced {
            assert!(matches!(
                follow.next_frame().await,
                Some(FollowFrame::End {
                    end: FollowEnd::Ended {
                        ending: AuthorizedSessionEnding::StartAgain {
                            reason: StartAgainReason::HistoryReplaced,
                            ..
                        },
                        ..
                    },
                    ..
                })
            ));
            self.reach.stale_follow_after_replacement += 1;
            return;
        }
        // A saved position is honoured whether or not its pin outlived a restart.
        let expected = self.model.after(self.pins[index].page.as_of.get());
        self.expect_exactly(&mut follow, expected).await;
        if self.pins[index].pin_gone {
            self.reach.saved_resume_after_restart += 1;
        }
    }

    /// A held pin of the current history: a pin of a replaced history cannot be followed, so a
    /// fresh one is taken instead.
    async fn pick_current_history_pin(&mut self, pick: u8) -> usize {
        let index = self.pick_pin(pick).await;
        if self.pins[index].history_replaced {
            return self.take_pin().await;
        }
        index
    }

    async fn save_during_join(&mut self, pick: u8) {
        let index = self.pick_current_history_pin(pick).await;
        let place = self.place();
        let id = format!("item-{place}");
        let text = format!("raced {place}");
        let save = {
            let writer = Arc::clone(&self.rig().writer);
            let key = self.session.key.clone();
            let event = writer.new_event(finished(&id, place, &text));
            tokio::spawn(async move { writer.commit_events(key, None, vec![event]).await })
        };
        let mut follow = self.follow_pin(index, self.after_pin(index)).await;
        let number = save
            .await
            .expect("task")
            .expect("saved")
            .durable_end()
            .expect("one");
        assert_eq!(number, self.model.head() + 1);
        self.model.events.push((number, place, text));
        self.finished.push((id, place));
        let expected = self.model.after(self.pins[index].page.as_of.get());
        self.expect_exactly(&mut follow, expected).await;
    }

    async fn baseline(&mut self) {
        let connection = self.rig().connect();
        let mut follow = follow_from(
            &connection,
            &self.reader,
            &self.session,
            FollowStart::BaselineAsOf { as_of: None },
            1 << 22,
        )
        .await;
        match next_frame_without_time(&mut follow).await {
            FollowFrame::Baseline { as_of, items, .. } => {
                assert_eq!(as_of.get(), self.model.head());
                assert_eq!(page_view(&items), self.model.as_of(self.model.head()));
            }
            other => panic!("a fresh follow starts with its baseline: {other:?}"),
        }
        self.expect_exactly(&mut follow, Vec::new()).await;
    }

    async fn correct(&mut self, id: &str, place: u64) {
        let text = format!("corrected {place} at {}", self.model.head() + 1);
        self.save(
            SessionLogEventPayload::ItemCorrected {
                item: reply(id, place, &text),
            },
            place,
            text,
        )
        .await;
    }

    async fn older_baseline(&mut self, pick: u8) {
        let index = self.live_pin_with_two_items(pick).await;
        let page = &self.pins[index].page;
        let requested = page.as_of;
        let (id, place) = self
            .finished
            .iter()
            .find(|(id, _)| page.items.iter().any(|item| item.id.as_str() == id))
            .expect("a finished item on the held page")
            .clone();
        self.save_finished("after the page").await;
        self.correct(&id, place).await;
        let expected = self.model.after(requested.get());
        assert!(expected.len() >= 2);

        let mut follow = self
            .follow_pin(
                index,
                FollowStart::BaselineAsOf {
                    as_of: Some(requested),
                },
            )
            .await;
        let FollowFrame::Baseline {
            history_id,
            as_of,
            items,
            ..
        } = next_frame_without_time(&mut follow).await
        else {
            panic!("expected the held page's baseline");
        };
        assert_eq!(history_id, self.pins[index].page.history_id);
        assert_eq!(as_of, requested);
        assert_eq!(items, self.pins[index].page.items);
        assert_eq!(page_view(&items), self.model.as_of(requested.get()));
        self.expect_exactly(&mut follow, expected).await;
        self.reach.older_baselines += 1;
    }

    async fn resume_applied(&mut self, pick: u8, applied: u8) {
        let index = self.pick_current_history_pin(pick).await;
        // Two more events so something is offered beyond what is applied.
        self.save_finished("offered").await;
        self.save_finished("offered").await;
        let after = self.pins[index].page.as_of.get();
        let expected = self.model.after(after);
        // At least the two saves above are offered; the screen applies strictly fewer.
        let applied_count = usize::from(applied) % expected.len();
        let offered = expected.len().min(applied_count + 2);
        assert!(
            applied_count < offered,
            "{applied_count} applied of {offered}"
        );
        let mut first = self.follow_pin(index, self.after_pin(index)).await;
        let offered_events = saved_events_through(&mut first, expected[offered - 1].0).await;
        assert_eq!(offered_events, expected[..offered]);
        // The link drops; the reader's screen holds only what it applied.
        drop(first);
        let resume_after = match applied_count {
            0 => after,
            count => expected[count - 1].0,
        };
        let mut resumed = self
            .follow_pin(
                index,
                FollowStart::AfterPosition {
                    position: SessionPosition::SavedHistory {
                        history_id: self.pins[index].page.history_id.clone(),
                        event: resume_after.into(),
                    },
                },
            )
            .await;
        let rest = self.model.after(resume_after);
        self.expect_exactly(&mut resumed, rest).await;
        self.reach.lagging_apply += 1;
    }

    async fn finish_draft(&mut self) {
        self.draft();
        let (id, place) = self.drafting.clone();
        let text = format!("final {place}");
        self.save(
            SessionLogEventPayload::ItemFinished {
                item: reply(&id, place, &text),
            },
            place,
            text,
        )
        .await;
        self.finished.push((id, place));
        let page_index = self.take_pin().await;
        assert!(
            page_view(&self.pins[page_index].page.items)
                .values()
                .any(|text| text.starts_with("final")),
            "the finish, not the draft, is what the page shows"
        );
        self.open_drafting().await;
    }

    /// Replaces the history under a pin of this run taken just before, then rereads and follows
    /// from that pin: both start again.
    async fn replace_history(&mut self) {
        let stale = self.take_pin().await;
        self.rig()
            .writer
            .replace_history(&self.session.key, false)
            .await
            .expect("replace");
        for pin in &mut self.pins {
            pin.history_replaced = true;
        }
        self.model = SavedModel::default();
        self.finished.clear();
        self.open_drafting().await;
        self.check_reread(stale).await;
        self.check_follow(stale).await;
    }

    /// Restarts the Router under a pin taken just before, then rereads it (gone) and follows
    /// from its saved position (exactly the rest).
    async fn restart(&mut self) {
        let survivor = self.take_pin().await;
        for pin in &mut self.pins {
            pin.connection = None;
            pin.pin_gone = true;
        }
        let rig = self.rig.take().expect("rig");
        self.rig = Some(rig.restart(true).await);
        // Restart repair closes the open drafting item with its last saved body.
        let (_, place) = self.drafting;
        let head = self.model.head() + 1;
        self.model.events.push((head, place, String::new()));
        self.open_drafting().await;
        self.check_reread(survivor).await;
        self.check_follow(survivor).await;
    }
}
