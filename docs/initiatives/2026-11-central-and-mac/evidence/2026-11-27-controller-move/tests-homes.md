# Test homes for the controller move

Source `6d72014860aed6ce77fd33a04d82299bfdeda109` (tree `52ccd69a73b721714674841a653ff1c2bc6bcdb5`). Detached verifier worktree, unchanged product tree. The three measured totals are **766 goes with its code, 67 stays and calls from outside, 480 knots**. They include 1313 named rows across 167 files. Test-function subset: 82 / 0 / 282.

The [full table](tests-homes-full-table.md) carries one row for every included item, all 480 knots, exact deciding names and the smallest cut. The summary limit and a one-line row per knot are incompatible at this count. The summary keeps the 250-line limit and links each file's exact rows.

## Counts by test file

| File | Goes | Stays | Knot | Total |
| --- | ---: | ---: | ---: | ---: |
| [src/session_owner_scripted_harness_test_support.rs](tests-homes-full-table.md#file-001) | 104 | 0 | 0 | 104 |
| [src/session_owner_preparation_fixture.rs](tests-homes-full-table.md#file-002) | 73 | 0 | 0 | 73 |
| [src/binding_store_fixture.rs](tests-homes-full-table.md#file-003) | 38 | 0 | 0 | 38 |
| [src/external_provider_supervisor/supervisor_test.rs](tests-homes-full-table.md#file-004) | 26 | 0 | 12 | 38 |
| [src/external_provider_supervisor/provider_write_custody_property_test.rs](tests-homes-full-table.md#file-005) | 35 | 0 | 0 | 35 |
| [src/external_provider_supervisor/tests/deferred_uncertainty_admission_test.rs](tests-homes-full-table.md#file-006) | 22 | 0 | 11 | 33 |
| [src/external_provider_supervisor/provider_error_category_test.rs](tests-homes-full-table.md#file-007) | 22 | 0 | 10 | 32 |
| [src/session_owner_registry_test.rs](tests-homes-full-table.md#file-008) | 20 | 0 | 10 | 30 |
| [src/external_provider_supervisor.rs](tests-homes-full-table.md#file-009) | 24 | 0 | 2 | 26 |
| [src/session_owner_scripted_harness_test.rs](tests-homes-full-table.md#file-010) | 26 | 0 | 0 | 26 |
| [src/session_owner_scripted_recovery_test.rs](tests-homes-full-table.md#file-011) | 26 | 0 | 0 | 26 |
| [src/external_provider_supervisor/tests/steer_work_receipt_test.rs](tests-homes-full-table.md#file-012) | 0 | 12 | 13 | 25 |
| [src/external_provider_supervisor/tests/restore_recovery_test.rs](tests-homes-full-table.md#file-013) | 12 | 1 | 10 | 23 |
| [src/external_provider_supervisor/tests/steered_input_join_test.rs](tests-homes-full-table.md#file-014) | 12 | 2 | 9 | 23 |
| [src/external_provider_supervisor/supervisor_test_pauses.rs](tests-homes-full-table.md#file-015) | 21 | 0 | 0 | 21 |
| [src/external_provider_supervisor/tests/restore_recovery/recovered_admission_test.rs](tests-homes-full-table.md#file-016) | 7 | 3 | 10 | 20 |
| [src/external_provider_supervisor/tests/restore_recovery/restore_readback_test.rs](tests-homes-full-table.md#file-017) | 8 | 0 | 12 | 20 |
| [src/external_provider_supervisor/provider_operation_property_test.rs](tests-homes-full-table.md#file-018) | 18 | 0 | 0 | 18 |
| [src/external_provider_supervisor/session_token_at_creation_test.rs](tests-homes-full-table.md#file-019) | 15 | 0 | 3 | 18 |
| [src/external_provider_runtime.rs](tests-homes-full-table.md#file-020) | 0 | 0 | 17 | 17 |
| [src/external_provider_supervisor/tests/notice_handover_fence_test.rs](tests-homes-full-table.md#file-021) | 0 | 5 | 12 | 17 |
| [tests/external_provider_supervisor/start_mode_tests.rs](tests-homes-full-table.md#file-022) | 0 | 5 | 12 | 17 |
| [src/session_owner_scripted_harness_loss_test_support.rs](tests-homes-full-table.md#file-023) | 16 | 0 | 0 | 16 |
| [src/session_store_lane_test.rs](tests-homes-full-table.md#file-024) | 15 | 0 | 1 | 16 |
| [src/external_provider_supervisor/tests/restore_recovery/admission_budget_test.rs](tests-homes-full-table.md#file-025) | 3 | 0 | 12 | 15 |
| [src/external_provider_runtime/owner_fixture.rs](tests-homes-full-table.md#file-026) | 0 | 0 | 14 | 14 |
| [src/external_provider_supervisor/tests/restore_recovery/fixture.rs](tests-homes-full-table.md#file-027) | 0 | 1 | 13 | 14 |
| [src/session_owner_scripted_competing_loss_test.rs](tests-homes-full-table.md#file-028) | 14 | 0 | 0 | 14 |
| [src/external_provider_supervisor/supervisor_named_points.rs](tests-homes-full-table.md#file-029) | 0 | 0 | 13 | 13 |
| [src/external_provider_supervisor/tests/managed_notice_test.rs](tests-homes-full-table.md#file-030) | 0 | 0 | 13 | 13 |
| [src/external_provider_runtime_initialization_test.rs](tests-homes-full-table.md#file-031) | 5 | 0 | 7 | 12 |
| [src/external_provider_supervisor/tests/restore_recovery/refusal_answers_test.rs](tests-homes-full-table.md#file-032) | 0 | 1 | 10 | 11 |
| [src/operation_machines/custody_machine_test.rs](tests-homes-full-table.md#file-033) | 11 | 0 | 0 | 11 |
| [src/operation_machines/uncertainty_cell_machine_test.rs](tests-homes-full-table.md#file-034) | 11 | 0 | 0 | 11 |
| [src/session_owner_door.rs](tests-homes-full-table.md#file-035) | 11 | 0 | 0 | 11 |
| [tests/external_provider_supervisor/cursor_settings_tests.rs](tests-homes-full-table.md#file-036) | 0 | 3 | 8 | 11 |
| [tests/integration/provider_acp_steering_route.rs](tests-homes-full-table.md#file-037) | 0 | 0 | 11 | 11 |
| [src/external_provider_runtime/owner_fixture_failures.rs](tests-homes-full-table.md#file-038) | 0 | 2 | 8 | 10 |
| [src/external_provider_supervisor/provider_operation_index_test.rs](tests-homes-full-table.md#file-039) | 10 | 0 | 0 | 10 |
| [src/external_provider_supervisor/operation_failure_cause_test.rs](tests-homes-full-table.md#file-040) | 7 | 0 | 2 | 9 |
| [src/external_provider_supervisor/tests/work_offer_admission_test.rs](tests-homes-full-table.md#file-041) | 4 | 0 | 5 | 9 |
| [src/provider_session_command_port_steer_admission_test.rs](tests-homes-full-table.md#file-042) | 0 | 2 | 7 | 9 |
| [src/session_owner_scripted_harness_work_test_support.rs](tests-homes-full-table.md#file-043) | 9 | 0 | 0 | 9 |
| [tests/external_provider_supervisor/lifecycle_tests.rs](tests-homes-full-table.md#file-044) | 0 | 0 | 9 | 9 |
| [tests/integration/provider_acp_loaded_only_races.rs](tests-homes-full-table.md#file-045) | 0 | 3 | 6 | 9 |
| [src/external_provider_supervisor/tests/notice_admission_test.rs](tests-homes-full-table.md#file-046) | 0 | 0 | 8 | 8 |
| [src/external_provider_supervisor/tests/restore_recovery/cancel_confirmation_test.rs](tests-homes-full-table.md#file-047) | 1 | 0 | 7 | 8 |
| [src/external_provider_supervisor/tests/restore_recovery/dispatch_eligibility_test.rs](tests-homes-full-table.md#file-048) | 0 | 0 | 8 | 8 |
| [src/operation_machines/operation_record_machine_test.rs](tests-homes-full-table.md#file-049) | 8 | 0 | 0 | 8 |
| [src/provider_queue_operation_registry.rs](tests-homes-full-table.md#file-050) | 8 | 0 | 0 | 8 |
| [src/provider_session_command_port_node_tap_test.rs](tests-homes-full-table.md#file-051) | 0 | 2 | 6 | 8 |
| [tests/integration/provider_router_close.rs](tests-homes-full-table.md#file-052) | 0 | 6 | 2 | 8 |
| [tests/integration/provider_send_races/direct_supervisor.rs](tests-homes-full-table.md#file-053) | 0 | 4 | 4 | 8 |
| [src/external_provider_supervisor/provider_admission_policy_test.rs](tests-homes-full-table.md#file-054) | 7 | 0 | 0 | 7 |
| [src/external_provider_supervisor/tests/restore_recovery/admission_race_test.rs](tests-homes-full-table.md#file-055) | 0 | 0 | 7 | 7 |
| [src/external_provider_supervisor/tests/setting_work_interest_test.rs](tests-homes-full-table.md#file-056) | 1 | 0 | 6 | 7 |
| [src/provider_acp_restore_seam_test.rs](tests-homes-full-table.md#file-057) | 0 | 1 | 6 | 7 |
| [src/external_provider_supervisor/provider_delivery_submission.rs](tests-homes-full-table.md#file-058) | 6 | 0 | 0 | 6 |
| [src/external_provider_supervisor/provider_operation_index.rs](tests-homes-full-table.md#file-059) | 6 | 0 | 0 | 6 |
| [src/external_provider_supervisor/tests/reconcile_reservation_test.rs](tests-homes-full-table.md#file-060) | 3 | 0 | 3 | 6 |
| [src/provider_session_command_port_literal_steer_test.rs](tests-homes-full-table.md#file-061) | 0 | 1 | 5 | 6 |
| [src/provider_session_command_port_prompt_admission_test.rs](tests-homes-full-table.md#file-062) | 0 | 1 | 5 | 6 |
| [src/provider_session_command_port_prompt_tool_test.rs](tests-homes-full-table.md#file-063) | 0 | 2 | 4 | 6 |
| [src/provider_session_command_port_turn_follow_up_test.rs](tests-homes-full-table.md#file-064) | 0 | 0 | 6 | 6 |
| [src/provider_session_setup_test.rs](tests-homes-full-table.md#file-065) | 6 | 0 | 0 | 6 |
| [src/session_owner_work_refusal_test.rs](tests-homes-full-table.md#file-066) | 5 | 0 | 1 | 6 |
| [src/session_store_lane.rs](tests-homes-full-table.md#file-067) | 6 | 0 | 0 | 6 |
| [tests/integration/external_provider_recovery.rs](tests-homes-full-table.md#file-068) | 0 | 0 | 6 | 6 |
| [tests/integration/provider_acp_delivery_route.rs](tests-homes-full-table.md#file-069) | 0 | 0 | 6 | 6 |
| [tests/integration/provider_acp_message_fifo.rs](tests-homes-full-table.md#file-070) | 0 | 0 | 6 | 6 |
| [src/external_provider_supervisor/harness_connection.rs](tests-homes-full-table.md#file-071) | 4 | 0 | 1 | 5 |
| [src/external_provider_supervisor/provider_operation_admission_test.rs](tests-homes-full-table.md#file-072) | 5 | 0 | 0 | 5 |
| [src/external_provider_supervisor/provider_owner_prompt_failure_test.rs](tests-homes-full-table.md#file-073) | 2 | 0 | 3 | 5 |
| [src/provider_session_command_port_acp_failure_test.rs](tests-homes-full-table.md#file-074) | 0 | 3 | 2 | 5 |
| [src/session_owner_registry_close_test.rs](tests-homes-full-table.md#file-075) | 0 | 0 | 5 | 5 |
| [src/session_owner_registry_publication_test.rs](tests-homes-full-table.md#file-076) | 1 | 0 | 4 | 5 |
| [src/collaboration_runtime/provider_retention_test.rs](tests-homes-full-table.md#file-077) | 0 | 2 | 2 | 4 |
| [src/external_provider_runtime/tests/lifecycle_attempt_test.rs](tests-homes-full-table.md#file-078) | 0 | 0 | 4 | 4 |
| [src/external_provider_runtime/tests/taken_reply_calls.rs](tests-homes-full-table.md#file-079) | 0 | 0 | 4 | 4 |
| [src/external_provider_supervisor/failure_projection_test.rs](tests-homes-full-table.md#file-080) | 0 | 0 | 4 | 4 |
| [src/external_provider_supervisor/provider_operation_failure_test.rs](tests-homes-full-table.md#file-081) | 3 | 0 | 1 | 4 |
| [src/external_provider_supervisor/tests/notice_started_turn_test.rs](tests-homes-full-table.md#file-082) | 0 | 0 | 4 | 4 |
| [src/external_provider_supervisor/tests/restore_recovery/shutdown_drain_test.rs](tests-homes-full-table.md#file-083) | 1 | 0 | 3 | 4 |
| [src/provider_queue_operation_registry_test.rs](tests-homes-full-table.md#file-084) | 4 | 0 | 0 | 4 |
| [src/provider_work_roots_test.rs](tests-homes-full-table.md#file-085) | 0 | 3 | 1 | 4 |
| [src/session_owner_door_creation.rs](tests-homes-full-table.md#file-086) | 4 | 0 | 0 | 4 |
| [src/session_owner_registry.rs](tests-homes-full-table.md#file-087) | 3 | 0 | 1 | 4 |
| [src/external_provider_supervisor/provider_owner_delivery.rs](tests-homes-full-table.md#file-088) | 3 | 0 | 0 | 3 |
| [src/external_provider_supervisor/tests/restore_recovery/prompt_custody_test.rs](tests-homes-full-table.md#file-089) | 0 | 0 | 3 | 3 |
| [src/external_provider_supervisor/tests/restore_recovery/reconcile_admission_test.rs](tests-homes-full-table.md#file-090) | 0 | 0 | 3 | 3 |
| [src/external_provider_supervisor/tests/uncertainty_admission_test.rs](tests-homes-full-table.md#file-091) | 0 | 0 | 3 | 3 |
| [src/provider_acp_session_loading_test.rs](tests-homes-full-table.md#file-092) | 0 | 0 | 3 | 3 |
| [src/provider_session_command_port_wait_recheck_test.rs](tests-homes-full-table.md#file-093) | 0 | 0 | 3 | 3 |
| [src/session_close_evidence_test.rs](tests-homes-full-table.md#file-094) | 3 | 0 | 0 | 3 |
| [src/session_owner_door_test.rs](tests-homes-full-table.md#file-095) | 2 | 0 | 1 | 3 |
| [src/session_owner_execution.rs](tests-homes-full-table.md#file-096) | 3 | 0 | 0 | 3 |
| [src/session_owner_lifecycle_reports.rs](tests-homes-full-table.md#file-097) | 3 | 0 | 0 | 3 |
| [src/binding_dispatch_permit_test.rs](tests-homes-full-table.md#file-098) | 2 | 0 | 0 | 2 |
| [src/binding_dispatch_permit.rs](tests-homes-full-table.md#file-099) | 2 | 0 | 0 | 2 |
| [src/external_provider_runtime/tests/generation_ownership_test.rs](tests-homes-full-table.md#file-100) | 0 | 0 | 2 | 2 |
| [src/external_provider_runtime/tests/opening_reply_custody_test.rs](tests-homes-full-table.md#file-101) | 0 | 0 | 2 | 2 |
| [src/external_provider_supervisor/clock_injection_test.rs](tests-homes-full-table.md#file-102) | 2 | 0 | 0 | 2 |
| [src/external_provider_supervisor/provider_conversation_backend.rs](tests-homes-full-table.md#file-103) | 2 | 0 | 0 | 2 |
| [src/external_provider_supervisor/provider_operation_failure.rs](tests-homes-full-table.md#file-104) | 2 | 0 | 0 | 2 |
| [src/external_provider_supervisor/provider_owner_prompt.rs](tests-homes-full-table.md#file-105) | 2 | 0 | 0 | 2 |
| [src/external_provider_supervisor/provider_session_scratch_test.rs](tests-homes-full-table.md#file-106) | 1 | 0 | 1 | 2 |
| [src/external_provider_supervisor/provider_settings_control_test.rs](tests-homes-full-table.md#file-107) | 1 | 0 | 1 | 2 |
| [src/external_provider_supervisor/tests/restore_recovery/writer_admission_test.rs](tests-homes-full-table.md#file-108) | 1 | 0 | 1 | 2 |
| [src/provider_acp_route_claim.rs](tests-homes-full-table.md#file-109) | 0 | 0 | 2 | 2 |
| [src/provider_cache_warm_test.rs](tests-homes-full-table.md#file-110) | 0 | 2 | 0 | 2 |
| [src/provider_operation_custody_test.rs](tests-homes-full-table.md#file-111) | 2 | 0 | 0 | 2 |
| [src/provider_session_command_port_test.rs](tests-homes-full-table.md#file-112) | 0 | 0 | 2 | 2 |
| [src/provider_session_setup.rs](tests-homes-full-table.md#file-113) | 2 | 0 | 0 | 2 |
| [src/session_owner_scripted_replay_test.rs](tests-homes-full-table.md#file-114) | 2 | 0 | 0 | 2 |
| [src/session_owner_storage.rs](tests-homes-full-table.md#file-115) | 2 | 0 | 0 | 2 |
| [tests/external_provider_supervisor/settings_projection_tests.rs](tests-homes-full-table.md#file-116) | 0 | 0 | 2 | 2 |
| [tests/external_provider_supervisor/supervisor_shutdown_tests.rs](tests-homes-full-table.md#file-117) | 0 | 0 | 2 | 2 |
| [tests/integration/provider_content_commands.rs](tests-homes-full-table.md#file-118) | 0 | 0 | 2 | 2 |
| [tests/provider_acp_delivery_route/provider_failure_tests.rs](tests-homes-full-table.md#file-119) | 0 | 0 | 2 | 2 |
| [src/collaboration_runtime/provider_retention_startup_test.rs](tests-homes-full-table.md#file-120) | 0 | 0 | 1 | 1 |
| [src/collaboration_runtime/shutdown_ownership_test.rs](tests-homes-full-table.md#file-121) | 0 | 0 | 1 | 1 |
| [src/external_provider_prompt_projection_test.rs](tests-homes-full-table.md#file-122) | 0 | 0 | 1 | 1 |
| [src/external_provider_runtime/runtime_test.rs](tests-homes-full-table.md#file-123) | 0 | 0 | 1 | 1 |
| [src/external_provider_runtime/tests/activation_handoff_test.rs](tests-homes-full-table.md#file-124) | 0 | 0 | 1 | 1 |
| [src/external_provider_runtime/tests/admission_lifecycle_test.rs](tests-homes-full-table.md#file-125) | 0 | 0 | 1 | 1 |
| [src/external_provider_runtime/tests/create_activation_recovery_test.rs](tests-homes-full-table.md#file-126) | 0 | 0 | 1 | 1 |
| [src/external_provider_runtime/tests/lifecycle_ending_test.rs](tests-homes-full-table.md#file-127) | 0 | 0 | 1 | 1 |
| [src/external_provider_runtime/tests/opening_reader_endings_test.rs](tests-homes-full-table.md#file-128) | 0 | 0 | 1 | 1 |
| [src/external_provider_runtime/tests/opening_wait_test.rs](tests-homes-full-table.md#file-129) | 0 | 0 | 1 | 1 |
| [src/external_provider_supervisor/provider_admission_policy.rs](tests-homes-full-table.md#file-130) | 1 | 0 | 0 | 1 |
| [src/external_provider_supervisor/provider_conversation_backend_test.rs](tests-homes-full-table.md#file-131) | 0 | 0 | 1 | 1 |
| [src/external_provider_supervisor/provider_full_access_guard_test.rs](tests-homes-full-table.md#file-132) | 1 | 0 | 0 | 1 |
| [src/external_provider_supervisor/provider_full_access_guard.rs](tests-homes-full-table.md#file-133) | 1 | 0 | 0 | 1 |
| [src/external_provider_supervisor/provider_operation_admission.rs](tests-homes-full-table.md#file-134) | 1 | 0 | 0 | 1 |
| [src/external_provider_supervisor/provider_operation_settlement_test.rs](tests-homes-full-table.md#file-135) | 1 | 0 | 0 | 1 |
| [src/external_provider_supervisor/provider_owner_operations.rs](tests-homes-full-table.md#file-136) | 1 | 0 | 0 | 1 |
| [src/external_provider_supervisor/provider_session_scratch.rs](tests-homes-full-table.md#file-137) | 1 | 0 | 0 | 1 |
| [src/external_provider_supervisor/provider_settings_control.rs](tests-homes-full-table.md#file-138) | 1 | 0 | 0 | 1 |
| [src/external_provider_supervisor/tests/cancel_after_turn_test.rs](tests-homes-full-table.md#file-139) | 0 | 0 | 1 | 1 |
| [src/external_provider_supervisor/tests/owner_skill_queue_test.rs](tests-homes-full-table.md#file-140) | 0 | 0 | 1 | 1 |
| [src/external_provider_supervisor/tests/persistence_overlay_test.rs](tests-homes-full-table.md#file-141) | 0 | 0 | 1 | 1 |
| [src/external_provider_supervisor/tests/provider_prompt_wire_test.rs](tests-homes-full-table.md#file-142) | 0 | 0 | 1 | 1 |
| [src/external_provider_supervisor/tests/restore_recovery/cursor_lost_session_test.rs](tests-homes-full-table.md#file-143) | 0 | 0 | 1 | 1 |
| [src/external_provider_supervisor/tests/restore_recovery/terminal_blocker_test.rs](tests-homes-full-table.md#file-144) | 0 | 0 | 1 | 1 |
| [src/operation_machines/custody_machine.rs](tests-homes-full-table.md#file-145) | 1 | 0 | 0 | 1 |
| [src/operation_machines/operation_record_machine.rs](tests-homes-full-table.md#file-146) | 1 | 0 | 0 | 1 |
| [src/operation_machines/uncertainty_cell_machine.rs](tests-homes-full-table.md#file-147) | 1 | 0 | 0 | 1 |
| [src/provider_model_catalog_test.rs](tests-homes-full-table.md#file-148) | 1 | 0 | 0 | 1 |
| [src/provider_model_catalog.rs](tests-homes-full-table.md#file-149) | 1 | 0 | 0 | 1 |
| [src/provider_operation_custody.rs](tests-homes-full-table.md#file-150) | 1 | 0 | 0 | 1 |
| [src/provider_session_setup/session_work_roots_test.rs](tests-homes-full-table.md#file-151) | 1 | 0 | 0 | 1 |
| [src/provider_session_setup/session_work_roots.rs](tests-homes-full-table.md#file-152) | 1 | 0 | 0 | 1 |
| [src/provider_startup_composition_test.rs](tests-homes-full-table.md#file-153) | 0 | 0 | 1 | 1 |
| [src/provider_test_support.rs](tests-homes-full-table.md#file-154) | 0 | 0 | 1 | 1 |
| [src/recipient_provider_owner_test.rs](tests-homes-full-table.md#file-155) | 0 | 0 | 1 | 1 |
| [src/session_close_evidence.rs](tests-homes-full-table.md#file-156) | 1 | 0 | 0 | 1 |
| [src/session_owner_door_recovery.rs](tests-homes-full-table.md#file-157) | 1 | 0 | 0 | 1 |
| [src/session_owner_scripted_activation_test.rs](tests-homes-full-table.md#file-158) | 1 | 0 | 0 | 1 |
| [src/session_owner_scripted_callback_test.rs](tests-homes-full-table.md#file-159) | 1 | 0 | 0 | 1 |
| [tests/external_provider_supervisor/initialization_authentication_test.rs](tests-homes-full-table.md#file-160) | 0 | 0 | 1 | 1 |
| [tests/integration/acp_metadata_projection.rs](tests-homes-full-table.md#file-161) | 0 | 0 | 1 | 1 |
| [tests/integration/external_provider_supervisor.rs](tests-homes-full-table.md#file-162) | 0 | 0 | 1 | 1 |
| [tests/integration/provider_acp_delivery_route/restored_mode_delivery.rs](tests-homes-full-table.md#file-163) | 0 | 0 | 1 | 1 |
| [tests/integration/provider_acp_queue_route.rs](tests-homes-full-table.md#file-164) | 0 | 0 | 1 | 1 |
| [tests/integration/provider_persistence_overlay.rs](tests-homes-full-table.md#file-165) | 0 | 0 | 1 | 1 |
| [tests/integration/provider_queue_settlement.rs](tests-homes-full-table.md#file-166) | 0 | 0 | 1 | 1 |
| [tests/integration/provider_send_races.rs](tests-homes-full-table.md#file-167) | 0 | 0 | 1 | 1 |

## Named fixtures and concrete runtime

| Fixture or probe | Uses and home |
| --- | --- |
| [src/session_owner_preparation_fixture.rs:10](https://github.com/agent-collaboration/agent-collaboration/blob/6d72014860aed6ce77fd33a04d82299bfdeda109/crates/codex-router-host/src/session_owner_preparation_fixture.rs#L10) | **Goes** as controller test support. Door constructor/fields, execution hooks, creation, and HarnessConnectionTestSupport. Host-side ACP and command-port wrappers that obtain the fixture still need their own seam. [src/session_owner_door.rs:72](https://github.com/agent-collaboration/agent-collaboration/blob/6d72014860aed6ce77fd33a04d82299bfdeda109/crates/codex-router-host/src/session_owner_door.rs#L72) · [src/session_owner_execution.rs:115](https://github.com/agent-collaboration/agent-collaboration/blob/6d72014860aed6ce77fd33a04d82299bfdeda109/crates/codex-router-host/src/session_owner_execution.rs#L115) · [src/external_provider_supervisor/harness_connection.rs:69](https://github.com/agent-collaboration/agent-collaboration/blob/6d72014860aed6ce77fd33a04d82299bfdeda109/crates/codex-router-host/src/external_provider_supervisor/harness_connection.rs#L69) · [src/external_provider_runtime.rs:107](https://github.com/agent-collaboration/agent-collaboration/blob/6d72014860aed6ce77fd33a04d82299bfdeda109/crates/codex-router-host/src/external_provider_runtime.rs#L107) |
| [src/binding_store_fixture.rs:8](https://github.com/agent-collaboration/agent-collaboration/blob/6d72014860aed6ce77fd33a04d82299bfdeda109/crates/codex-router-host/src/binding_store_fixture.rs#L8) | **Goes** as controller test support. BindingUncertainty, session store lane/storage pauses, supervisor owner prompt and admission use BindingStoreFixture or BindingFixtureWait. Staying command-port tests also use these controls. [src/binding_dispatch_permit.rs:28](https://github.com/agent-collaboration/agent-collaboration/blob/6d72014860aed6ce77fd33a04d82299bfdeda109/crates/codex-router-host/src/binding_dispatch_permit.rs#L28) · [src/session_store_lane.rs:466](https://github.com/agent-collaboration/agent-collaboration/blob/6d72014860aed6ce77fd33a04d82299bfdeda109/crates/codex-router-host/src/session_store_lane.rs#L466) · [src/session_owner_storage.rs:155](https://github.com/agent-collaboration/agent-collaboration/blob/6d72014860aed6ce77fd33a04d82299bfdeda109/crates/codex-router-host/src/session_owner_storage.rs#L155) · [src/external_provider_supervisor/provider_owner_prompt.rs:119](https://github.com/agent-collaboration/agent-collaboration/blob/6d72014860aed6ce77fd33a04d82299bfdeda109/crates/codex-router-host/src/external_provider_supervisor/provider_owner_prompt.rs#L119) · [src/provider_session_command_port_turn_follow_up_test.rs:4](https://github.com/agent-collaboration/agent-collaboration/blob/6d72014860aed6ce77fd33a04d82299bfdeda109/crates/codex-router-host/src/provider_session_command_port_turn_follow_up_test.rs#L4) |
| [src/external_provider_runtime/owner_fixture_failures.rs:1](https://github.com/agent-collaboration/agent-collaboration/blob/6d72014860aed6ce77fd33a04d82299bfdeda109/crates/codex-router-host/src/external_provider_runtime/owner_fixture_failures.rs#L1) | **Knot** at the seam. The gated supervisor module, ACP fixture create, command-port steer error conversion and tests use it. ACP-specific functions name ExternalProviderRuntimeError, ACP RestoreFailure or ACP settings evidence alongside moving projections. The two neutral helpers remain Host-compatible. Smallest cut is to keep ACP translation in Host support and test neutral projections beside the controller. [src/external_provider_supervisor.rs:13](https://github.com/agent-collaboration/agent-collaboration/blob/6d72014860aed6ce77fd33a04d82299bfdeda109/crates/codex-router-host/src/external_provider_supervisor.rs#L13) · [src/provider_session_command_port.rs:732](https://github.com/agent-collaboration/agent-collaboration/blob/6d72014860aed6ce77fd33a04d82299bfdeda109/crates/codex-router-host/src/provider_session_command_port.rs#L732) · [src/external_provider_runtime/owner_fixture_failures.rs:367](https://github.com/agent-collaboration/agent-collaboration/blob/6d72014860aed6ce77fd33a04d82299bfdeda109/crates/codex-router-host/src/external_provider_runtime/owner_fixture_failures.rs#L367) |
| [src/external_provider_supervisor/harness_connection.rs:87](https://github.com/agent-collaboration/agent-collaboration/blob/6d72014860aed6ce77fd33a04d82299bfdeda109/crates/codex-router-host/src/external_provider_supervisor/harness_connection.rs#L87) / [src/external_provider_supervisor.rs:167](https://github.com/agent-collaboration/agent-collaboration/blob/6d72014860aed6ce77fd33a04d82299bfdeda109/crates/codex-router-host/src/external_provider_supervisor.rs#L167) | **Knot**, two test-only fields on ExternalProviderBinding and RuntimeBinding. Constructor and runtime_for carry the same concrete type. Keep the typed production binding and place concrete fixture lookup in Host test support. |
| [src/external_provider_supervisor.rs:212](https://github.com/agent-collaboration/agent-collaboration/blob/6d72014860aed6ce77fd33a04d82299bfdeda109/crates/codex-router-host/src/external_provider_supervisor.rs#L212) / [src/external_provider_supervisor.rs:445](https://github.com/agent-collaboration/agent-collaboration/blob/6d72014860aed6ce77fd33a04d82299bfdeda109/crates/codex-router-host/src/external_provider_supervisor.rs#L445) | **Knot**, runtime_for's return type and the constructor's cfg(test) calls fixture_owner_door and remember_fixture_door. Those functions belong to Host's ExternalProviderRuntime fixture. These cfg sites add no shipping dependency. |

## Names crossing the cut

- **151 names used by staying product code.** The [public list](tests-homes-full-table.md#used-by-staying-product-code) gives the names and caller locations. Examples include work roots from startup, session_owner_for/snapshots from Host loading, subscribe_completions from retention and the shared restore projection from Host loading.
- **164 names used only by currently staying tests.** The [test-only list](tests-homes-full-table.md#named-only-by-currently-staying-tests) gives each name and requester. These are exposure pressure in unresolved knots, with no new public grant. Examples are the retained-result probe, the old concrete runtime accessor and private restore assertions.

## Fresh index, changed files and checks

- Reused the prior measure.ts, refine-mixed.ts, file-classes.ts and LSIF/syntax readers. Loaded last morning's file classes, pinned HEAD, applied the current overrides, and updated the shifted dynamic dispatch and source-example anchors plus the stale report class-count constant.
- Command port and all cache-warming files stay Host. provider_session_scratch.rs moves Controller. From 874324e01, Git reports these additions, all Controller: `src/external_provider_supervisor/restore_failure_text.rs` · `src/provider_session_setup/session_work_roots.rs` · `src/provider_session_setup/session_work_roots_test.rs`. There are no file renames in that diff. The roots case moves by extraction.
- The fresh rust-analyzer 1.88 LSIF completed in 277.55 s, with 5,086 documents, 1,840,155 ranges and 269,260 reference results. The previous index check passed the three core::pending lookups, three exact method/reference comparisons and HarnessConnection::session_provider dispatch. measure.ts, refine-mixed.ts and the prior report count check completed.
- The proposed dependencies are the current design's neutral controller dependencies and the separately planned neutral task-loop crate. I treated reference/type uses of that loop as prospective neutral. Concrete adapter types remain knots. The final dependency allowlist still belongs to the crate-moving piece.
- Ten source rows reopened by hand, including five knots:

| Source | Home | Deciding source read |
| --- | --- | --- |
| [src/provider_session_setup/session_work_roots_test.rs:8](https://github.com/agent-collaboration/agent-collaboration/blob/6d72014860aed6ce77fd33a04d82299bfdeda109/crates/codex-router-host/src/provider_session_setup/session_work_roots_test.rs#L8) | Goes with its code | Direct call to moved pure session_work_roots, literal expected vector. |
| [src/binding_dispatch_permit_test.rs:6](https://github.com/agent-collaboration/agent-collaboration/blob/6d72014860aed6ce77fd33a04d82299bfdeda109/crates/codex-router-host/src/binding_dispatch_permit_test.rs#L6) | Goes with its code | BindingUncertainty and eligibility watcher move, with generic Hegel and future support. |
| [src/external_provider_supervisor/clock_injection_test.rs:10](https://github.com/agent-collaboration/agent-collaboration/blob/6d72014860aed6ce77fd33a04d82299bfdeda109/crates/codex-router-host/src/external_provider_supervisor/clock_injection_test.rs#L10) | Goes with its code | Constructs an empty supervisor with new_with_hub and checks private started_at_ms. SQLite store and clock are neutral. |
| [src/external_provider_supervisor/provider_admission_policy_test.rs:12](https://github.com/agent-collaboration/agent-collaboration/blob/6d72014860aed6ce77fd33a04d82299bfdeda109/crates/codex-router-host/src/external_provider_supervisor/provider_admission_policy_test.rs#L12) | Goes with its code | AdmissionRequest and EarlierOperation move. The session helper uses a protocol-only binding value with no live harness. |
| [src/external_provider_supervisor/tests/restore_recovery/fixture.rs:22](https://github.com/agent-collaboration/agent-collaboration/blob/6d72014860aed6ce77fd33a04d82299bfdeda109/crates/codex-router-host/src/external_provider_supervisor/tests/restore_recovery/fixture.rs#L22) | Stays and calls from outside | Uses session_owner_for and snapshots. Staying provider_acp_session_loading.rs:227–229 uses the same pair in product. |
| [src/external_provider_prompt_projection_test.rs:4](https://github.com/agent-collaboration/agent-collaboration/blob/6d72014860aed6ce77fd33a04d82299bfdeda109/crates/codex-router-host/src/external_provider_prompt_projection_test.rs#L4) | Knot | Constructs ACP ExternalProviderPromptOutcome and calls the controller-shaped projection. Preserve adapter-level behavior in Host, isolate neutral projection if needed. |
| [src/external_provider_supervisor/operation_failure_cause_test.rs:38](https://github.com/agent-collaboration/agent-collaboration/blob/6d72014860aed6ce77fd33a04d82299bfdeda109/crates/codex-router-host/src/external_provider_supervisor/operation_failure_cause_test.rs#L38) | Knot | Calls Host coded_load_outcome and controller restore_operation_failure. Split the table into typed Host and exact controller text assertions using the same fixture inputs. |
| [src/external_provider_supervisor.rs:212](https://github.com/agent-collaboration/agent-collaboration/blob/6d72014860aed6ce77fd33a04d82299bfdeda109/crates/codex-router-host/src/external_provider_supervisor.rs#L212) | Knot | Returns concrete ExternalProviderRuntime from RuntimeBinding.runtime. Keep the harness lookup in Host test support. |
| [src/external_provider_supervisor/harness_connection.rs:87](https://github.com/agent-collaboration/agent-collaboration/blob/6d72014860aed6ce77fd33a04d82299bfdeda109/crates/codex-router-host/src/external_provider_supervisor/harness_connection.rs#L87) | Knot | ExternalProviderBinding.runtime explicitly stores an ACP runtime under cfg(test). Keep the concrete fixture attachment with the Host. |
| [src/collaboration_runtime/provider_retention_startup_test.rs:50](https://github.com/agent-collaboration/agent-collaboration/blob/6d72014860aed6ce77fd33a04d82299bfdeda109/crates/codex-router-host/src/collaboration_runtime/provider_retention_startup_test.rs#L50) | Knot | Actual Host startup needs hold_live_operation and publish_held_result in addition to public subscribe_completions. Named-point helper uses private controller state. Keep Host composition, split the held-result mechanism assertion. |

## What could not be resolved

The active index missed 12 of 372 tracked Host Rust sources. Five supervisor test sources were recovered with syntax. 90 included rows carry deferred or source-only evidence, and 9 test bodies had no deciding indexed reference. The full table names them. The totals are the measured inventory with provisional rows included. There is no claim of feature-complete name resolution, an executable moved crate, or test execution.

Test functions and named fixture/probe items are the counting unit. Imports and anonymous impl blocks provide evidence. Stock test targets were not executed. The product worktree was clean at the requested pin.
