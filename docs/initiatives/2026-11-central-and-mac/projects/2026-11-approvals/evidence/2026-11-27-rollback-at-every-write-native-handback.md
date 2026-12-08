🐒 Implementer A handback for native approvals DEL-03, V3 case 4. Pushed test/approval-store-rollback-at-every-write at 49fc80ed13cad6f90f29b3a640ab9aad11339faa, tree 1b24e0ecef173946f4e4febedba60c0abd9b0563, parent 6d72014860aed6ce77fd33a04d82299bfdeda109. The remote ref and clean worktree were checked after the push. The commit contains only crates/fleet-approvals/tests. No PR was opened.

27 native cases cover 25 map changes and 105 injected write ordinals. Each cut returns the injected Unavailable, hits the same write prefix as the successful command, and compares reopened SQLite rows before applying once successfully. The extra native snapshot includes retained cutoffs and compact endings, destination notice/read fields, run cleanup fields, the linked operation row, applying time and checked attempts. The five-term Workerd snapshot was left intact.

| Change | Test | Writes cut | Map comparison |
| --- | --- | --- | --- |
| 1 | people_raise_rolls_back_the_request_destination_and_deadline | 3 | Request, People destination, due. Holder floor upstream. |
| 4 | a_due_raise_replay_rolls_back_the_timeout_until_its_receipt_commits | 3 | Timeout, attempt clear, due. Holder floor upstream. |
| 9 | a_late_stop_rolls_back_the_timeout_and_its_new_retention_due_work | 3 | Timeout, attempt clear, due. Holder floor upstream. |
| 10 | a_stop_rolls_back_closing_an_owed_ending | 1 | Delivery close. Holder floor upstream. |
| 11 | a_person_decision_rolls_back_its_ending_result_and_time | 7 | Matches existing-actor branch including floor. First actor mint held. |
| 12 | a_late_person_decision_rolls_back_its_timeout_and_retained_reply | 7 | Matches deadline branch with existing actor, including floor. First actor mint held. |
| 13 | an_invalid_person_answer_rolls_back_its_result_without_ending_the_request | 3 | Matches existing-actor branch. First actor mint held. |
| 15 | a_session_decision_rolls_back_its_ending_and_retained_result | 6 | End, attempt clear, due and 3 log writes. Session floor upstream. |
| 16 | a_fresh_late_session_decision_rolls_back_its_timeout_and_reply | 6 | Timeout, attempt clear, due and 3 log writes. Session floor upstream. |
| 17 | a_conflicting_session_decision_rolls_back_expiring_the_selected_request | 3 | Timeout, attempt clear, due after a real operation collision. Session floor upstream. |
| 18 | passing_on_rolls_back_the_destination_and_retained_result | 5 | Forward to People, append destination and 3 log writes. Session floor upstream. |
| 19 | a_fresh_late_pass_on_rolls_back_its_timeout_and_reply | 6 | Timeout, attempt clear, due and 3 log writes. Session floor upstream. |
| 20 | a_pass_on_replay_rolls_back_expiring_its_waiting_request | 3 | Exact pass-on replay, timeout, attempt clear and due. Session floor upstream. |
| 22 | a_person_read_at_the_deadline_rolls_back_its_timeout | 4 | Matches People read, including floor. |
| 23 | a_people_page_rolls_back_every_timeout_together | 7 | Matches People list, 3 per selected row and 1 floor. |
| 24 | the_first_session_read_rolls_back_settling_its_notice | 1 | Notice read and post-commit settlement. Session floor upstream. |
| 25 | passing_the_cutoff_rolls_back_the_floor_without_erasing_the_request | 1 | Matches capped cutoff written by the ending-is-owed lookup. |
| 27 | recovery_rolls_back_timing_out_a_waiting_approval | 3 | Timeout, attempt clear and due. Holder floor upstream. |
| 29 | not_held_rolls_back_closing_delivery_until_the_answer_commits | 1 | Delivery close. Holder floor upstream. |
| 38 | notice_recovery_rolls_back_a_timeout_without_delivering_the_old_notice | 3 | Matches store set. Composition also persists the floor for a returned page. |
| 39 | erasure_rolls_back_the_marker_and_all_deletions | 6 | Active-run marker, remove destinations, tagged log, request, attempt and due. Deadline floor upstream. |
| 40 | retiring_marker_cleanup_rolls_back_a_full_page_and_its_next_due_time | 4 | 64-row deletion, marker due stamp, attempt clear and next due. Deadline floor upstream. |
| 41 | enrollment_cleanup_rolls_back_parking_while_retired_markers_remain; enrollment_cleanup_rolls_back_deleting_a_full_page_and_rescheduling_the_rest; enrollment_cleanup_rolls_back_deleting_the_last_run | 3 / 4 / 4 | Park, 63-run bounded drain and final-anchor removal. Final also issues the empty old-runs delete. Deadline floor upstream. |
| 42 | the_last_marker_page_rolls_back_waking_parked_enrollment_cleanup | 7 | Four marker cleanup statements plus three wake statements. Deadline floor upstream. |
| 43 | the_approval_time_writer_rolls_back_an_advance_and_keeps_the_prior_floor | 1 | Matches direct ApprovalApplyingTime::persist through the statement executor. The surrounding composition loan is outside this fixture. |
| 44 | No native store case | 0 | Held by ruling. Raw Engine attempt and projection inside deadline composition. |

No writes to cut on the tested unchanged branches. These were the exact person decision replays (11–13), saved session decision replay (15), pre-deadline pass-on replay (20), repeated notice read (24), pre-cutoff owed lookup (25), recovery of an already-owed ending (27), repeated NotHeld (29), and an older time sample (43).

Full gates on the restored checkout. CC=/usr/bin/clang CXX=/usr/bin/clang++ with the existing target and signing runner.
- cargo nextest run --locked -p fleet-approvals --no-tests fail --no-fail-fast --success-output final. 87 passed, 0 failed, 0 skipped, exit 0.
- cargo fmt --check. Exit 0.
- cargo clippy --locked -p fleet-approvals --all-targets -- -D warnings. Exit 0.
- Cargo’s discovery printed invalid manifest diagnostics for upstream worker templates in the cache. It continued to the requested crate, and both the test and Clippy commands exited 0.

Three wrong builds, one exact test per run, each exited 100 with 1 test failed. All copies were restored byte-for-byte and git diff was clean after each and after commit.
- #1 committed after the injected second write. Reopened rows leaked the approval and People destination, so the rollback assertion failed at write 2.
- #15 omitted the retained log’s approval-row tag while reporting one changed row. The positive join returned no linked request and failed.
- #40 reduced the retired marker page from 64 to 63. The assertion found 2 markers after the operation, where 1 had to remain. 
Raw receipts: /Users/shravansunder/code/projects/codex-router.feat-link-work-waits-for-registration/tmp/2026-11-27-approval-store-rollback/

Reach limits and file evidence.
- #44 stays with composition or Host. central-link-call-composition/src/approval_deadline.rs:63–91,144–189 owns the due loan, floor and corrupt-attempt branch. fleet-engine/src/machine_event_engine/checked_attempts.rs:259–274 executes the attempt through the raw executor and refreshes its projection.
- The first-person actor writes on #11–13 are held. fleet-actor-identity/src/person_actor_repository.rs:34–47,83–113 inserts actor_identities and actor_persons through the raw executor. The covered cases authenticate the person on the same loan and select the existing actor branch through the actual person entry.
- Floor writes above the holder, session, notice and deadline store entries remain composition proof. Holder floor is in approval_dispatch.rs:203–229, deadline floor in approval_deadline.rs:161–164, session floor in parent_session_dispatch.rs:283–289, and the notice page floor in approval_notice_recovery.rs:219–237 (the last one is omitted from the map’s row 38). #43 tests the public floor writer at fleet-approvals/src/approval_time_statement.rs:17–59. #25 reaches the independent capped write at approval_lookup.rs:102–119 through the actual ending-is-owed store entry.
- No execution-thread reference or work-trail grant for this piece was supplied or found in the two approvals board projects. This handback retains the exact receipts and boundaries.
