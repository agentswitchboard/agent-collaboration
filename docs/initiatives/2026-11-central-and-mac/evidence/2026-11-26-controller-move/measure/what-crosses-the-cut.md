# What crosses the controller cut

Host pin `ccc05d20b9bfa91b41ccfa9145c93b048ab48b61` on `feat/harness-connection-seam`. Classification input is inventory table 1 at design `8245c08c8`, with the brief’s overrides.

## File classes

Paths are relative to `crates/codex-router-host/src`. All 281 tracked source files are included, even when the graph has no active module for a file.

| File | Class | Class source | File mapped from an emitted module |
| --- | --- | --- | --- |
| `app_server_endpoint_guard.rs` | Host | Brief default for unlisted files | yes |
| `app_server_shutdown.rs` | Host | Brief default for unlisted files | yes |
| `auth_file_reload.rs` | Host | Brief default for unlisted files | yes |
| `auth_file_reload/native_auth_reload.rs` | Host | Brief default for unlisted files | yes |
| `auth_file_reload/native_file_events.rs` | Host | Brief default for unlisted files | yes |
| `backend_publication.rs` | Host | Brief default for unlisted files | yes |
| `binding_dispatch_permit.rs` | Host | Brief default for unlisted files | yes |
| `binding_dispatch_permit_test.rs` | Host | Brief default for unlisted files | — |
| `binding_store_fixture.rs` | Host | Brief default for unlisted files | — |
| `child_diagnostics.rs` | Host | Brief default for unlisted files | yes |
| `child_diagnostics_test.rs` | Host | Brief default for unlisted files | — |
| `claude_code_peer_delivery_route.rs` | Host | Brief default for unlisted files | yes |
| `claude_provider_launch_environment.rs` | Host | Brief default for unlisted files | yes |
| `codex_conversation_recording_composition.rs` | Host | Brief default for unlisted files | yes |
| `codex_update_preparation.rs` | Host | Brief default for unlisted files | yes |
| `collaboration_runtime.rs` | Host | Inventory table 1 | yes |
| `collaboration_runtime/collaboration_api_serving.rs` | Host | Brief default for unlisted files | yes |
| `collaboration_runtime/lifecycle.rs` | Host | Brief default for unlisted files | yes |
| `collaboration_runtime/message_startup.rs` | Host | Brief default for unlisted files | yes |
| `collaboration_runtime/message_startup_cases.rs` | Host | Brief default for unlisted files | — |
| `collaboration_runtime/native_backend.rs` | Host | Brief default for unlisted files | yes |
| `collaboration_runtime/provider_retention.rs` | Host | Inventory table 1 | yes |
| `collaboration_runtime/provider_retention_startup_test.rs` | Host | Inventory table 1 | — |
| `collaboration_runtime/provider_retention_test.rs` | Host | Inventory table 1 | — |
| `collaboration_runtime/schema_bundle_retention.rs` | Host | Brief default for unlisted files | yes |
| `collaboration_runtime/scratch_sweep.rs` | Host | Brief default for unlisted files | yes |
| `collaboration_runtime/scratch_sweep_test.rs` | Host | Brief default for unlisted files | — |
| `collaboration_runtime/shutdown_ownership_test.rs` | Host | Brief default for unlisted files | — |
| `collaboration_runtime/startup_composition.rs` | Host | Brief default for unlisted files | yes |
| `collaboration_runtime/startup_failure_tests.rs` | Host | Brief default for unlisted files | — |
| `debug_inbox_limit_test.rs` | Host | Brief default for unlisted files | — |
| `debug_readiness_timing.rs` | Host | Brief default for unlisted files | yes |
| `explicit_app_server_restart.rs` | Host | Brief default for unlisted files | yes |
| `explicit_router_restart.rs` | Host | Brief default for unlisted files | yes |
| `external_provider_approval_context.rs` | Controller | Brief override | yes |
| `external_provider_prompt_projection_test.rs` | Mixed | Inventory table 1 | — |
| `external_provider_runtime.rs` | ACP | Brief runtime override | yes |
| `external_provider_runtime/acp_scripted_fixture.rs` | ACP | Brief runtime override | — |
| `external_provider_runtime/approval_dispatch_test.rs` | ACP | Brief runtime override | — |
| `external_provider_runtime/fixture_tests.rs` | ACP | Brief runtime override | — |
| `external_provider_runtime/live_test.rs` | ACP | Brief runtime override | — |
| `external_provider_runtime/owner_fixture.rs` | ACP | Brief runtime override | — |
| `external_provider_runtime/robustness_test.rs` | ACP | Brief runtime override | — |
| `external_provider_runtime/runtime_test.rs` | ACP | Brief runtime override | — |
| `external_provider_runtime/tests/activation_handoff_test.rs` | ACP | Brief runtime override | — |
| `external_provider_runtime/tests/admission_lifecycle_test.rs` | ACP | Brief runtime override | — |
| `external_provider_runtime/tests/create_activation_recovery_test.rs` | ACP | Brief runtime override | — |
| `external_provider_runtime/tests/generation_ownership_test.rs` | ACP | Brief runtime override | — |
| `external_provider_runtime/tests/lifecycle_attempt_test.rs` | ACP | Brief runtime override | — |
| `external_provider_runtime/tests/lifecycle_ending_test.rs` | ACP | Brief runtime override | — |
| `external_provider_runtime/tests/mcp_shutdown_test.rs` | ACP | Brief runtime override | — |
| `external_provider_runtime/tests/opening_binding_model_test.rs` | ACP | Brief runtime override | — |
| `external_provider_runtime/tests/opening_close_race_test.rs` | ACP | Brief runtime override | — |
| `external_provider_runtime/tests/opening_reader_endings_test.rs` | ACP | Brief runtime override | — |
| `external_provider_runtime/tests/opening_reader_retirement_test.rs` | ACP | Brief runtime override | — |
| `external_provider_runtime/tests/opening_readmission_test.rs` | ACP | Brief runtime override | — |
| `external_provider_runtime/tests/opening_reply_custody_test.rs` | ACP | Brief runtime override | — |
| `external_provider_runtime/tests/opening_taken_reply_test.rs` | ACP | Brief runtime override | — |
| `external_provider_runtime/tests/opening_wait_test.rs` | ACP | Brief runtime override | — |
| `external_provider_runtime/tests/opening_writer_lifetime_test.rs` | ACP | Brief runtime override | — |
| `external_provider_runtime/tests/prompt_terminal_custody_test.rs` | ACP | Brief runtime override | — |
| `external_provider_runtime/tests/restore_opening_state_test.rs` | ACP | Brief runtime override | — |
| `external_provider_runtime/tests/restore_setter_claim_test.rs` | ACP | Brief runtime override | — |
| `external_provider_runtime/tests/taken_reply_calls.rs` | ACP | Brief runtime override | — |
| `external_provider_runtime_initialization_test.rs` | Mixed | Inventory table 1 | — |
| `external_provider_supervisor.rs` | Mixed | Inventory table 1 | yes |
| `external_provider_supervisor/clock_injection_test.rs` | Controller | Inventory table 1 | — |
| `external_provider_supervisor/failure_projection_test.rs` | Mixed | Inventory table 1 | — |
| `external_provider_supervisor/harness_connection.rs` | Controller | Brief override | yes |
| `external_provider_supervisor/provider_admission_policy.rs` | Controller | Inventory table 1 | yes |
| `external_provider_supervisor/provider_admission_policy_test.rs` | Controller | Inventory table 1 | — |
| `external_provider_supervisor/provider_conversation_backend.rs` | Mixed | Inventory table 1 | yes |
| `external_provider_supervisor/provider_conversation_backend_test.rs` | Mixed | Inventory table 1 | — |
| `external_provider_supervisor/provider_delivery_submission.rs` | Controller | Inventory table 1 | — |
| `external_provider_supervisor/provider_error_category_test.rs` | Mixed | Inventory table 1 | — |
| `external_provider_supervisor/provider_error_trace_capture.rs` | Host | Inventory table 1 | — |
| `external_provider_supervisor/provider_full_access_guard.rs` | Controller | Inventory table 1 | yes |
| `external_provider_supervisor/provider_full_access_guard_test.rs` | Controller | Inventory table 1 | — |
| `external_provider_supervisor/provider_notice_delivery.rs` | ACP | Inventory table 1 | yes |
| `external_provider_supervisor/provider_operation_admission.rs` | Controller | Inventory table 1 | yes |
| `external_provider_supervisor/provider_operation_admission_test.rs` | Controller | Inventory table 1 | — |
| `external_provider_supervisor/provider_operation_failure.rs` | Mixed | Inventory table 1 | yes |
| `external_provider_supervisor/provider_operation_failure_test.rs` | Mixed | Inventory table 1 | — |
| `external_provider_supervisor/provider_operation_finish.rs` | Controller | Inventory table 1 | yes |
| `external_provider_supervisor/provider_operation_handoff.rs` | Controller | Inventory table 1 | yes |
| `external_provider_supervisor/provider_operation_index.rs` | Controller | Inventory table 1 | yes |
| `external_provider_supervisor/provider_operation_index_test.rs` | Controller | Inventory table 1 | — |
| `external_provider_supervisor/provider_operation_property_test.rs` | Controller | Inventory table 1 | — |
| `external_provider_supervisor/provider_operation_settlement_test.rs` | Controller | Inventory table 1 | — |
| `external_provider_supervisor/provider_owner_delivery.rs` | Mixed | Inventory table 1 | yes |
| `external_provider_supervisor/provider_owner_operations.rs` | Mixed | Inventory table 1 | yes |
| `external_provider_supervisor/provider_owner_prompt.rs` | Mixed | Inventory table 1 | yes |
| `external_provider_supervisor/provider_prompt_contents.rs` | Mixed | Inventory table 1 | yes |
| `external_provider_supervisor/provider_session_inspection.rs` | Controller | Inventory table 1 | yes |
| `external_provider_supervisor/provider_session_lifecycle.rs` | Controller | Inventory table 1 | yes |
| `external_provider_supervisor/provider_session_scratch.rs` | Host | Inventory table 1 | yes |
| `external_provider_supervisor/provider_session_scratch_test.rs` | Mixed | Inventory table 1 | — |
| `external_provider_supervisor/provider_settings_control.rs` | Mixed | Inventory table 1 | yes |
| `external_provider_supervisor/provider_settings_control_test.rs` | Controller | Inventory table 1 | — |
| `external_provider_supervisor/provider_write_custody_property_test.rs` | Controller | Inventory table 1 | — |
| `external_provider_supervisor/session_token_at_creation_test.rs` | Mixed | Inventory table 1 | — |
| `external_provider_supervisor/supervisor_named_points.rs` | Host | Inventory table 1 | — |
| `external_provider_supervisor/supervisor_test.rs` | Mixed | Inventory table 1 | — |
| `external_provider_supervisor/supervisor_test_pauses.rs` | Controller | Inventory table 1 | — |
| `external_provider_supervisor/tests/cancel_after_turn_test.rs` | Controller | Inventory table 1 | — |
| `external_provider_supervisor/tests/deferred_uncertainty_admission_test.rs` | Mixed | Inventory table 1 | — |
| `external_provider_supervisor/tests/managed_notice_test.rs` | ACP | Inventory table 1 | — |
| `external_provider_supervisor/tests/notice_admission_test.rs` | ACP | Inventory table 1 | — |
| `external_provider_supervisor/tests/notice_handover_fence_test.rs` | ACP | Inventory table 1 | — |
| `external_provider_supervisor/tests/notice_started_turn_test.rs` | ACP | Inventory table 1 | — |
| `external_provider_supervisor/tests/owner_skill_queue_test.rs` | Mixed | Inventory table 1 | — |
| `external_provider_supervisor/tests/persistence_overlay_test.rs` | Controller | Inventory table 1 | — |
| `external_provider_supervisor/tests/provider_prompt_wire_test.rs` | ACP | Inventory table 1 | — |
| `external_provider_supervisor/tests/reconcile_reservation_test.rs` | Mixed | Inventory table 1 | — |
| `external_provider_supervisor/tests/restore_recovery/admission_budget_test.rs` | Controller | Inventory table 1 | — |
| `external_provider_supervisor/tests/restore_recovery/admission_race_test.rs` | Controller | Inventory table 1 | — |
| `external_provider_supervisor/tests/restore_recovery/cancel_confirmation_test.rs` | Controller | Inventory table 1 | — |
| `external_provider_supervisor/tests/restore_recovery/cursor_lost_session_test.rs` | ACP | Inventory table 1 | — |
| `external_provider_supervisor/tests/restore_recovery/dispatch_eligibility_test.rs` | Controller | Inventory table 1 | — |
| `external_provider_supervisor/tests/restore_recovery/fixture.rs` | Host | Inventory table 1 | — |
| `external_provider_supervisor/tests/restore_recovery/prompt_custody_test.rs` | Controller | Inventory table 1 | — |
| `external_provider_supervisor/tests/restore_recovery/reconcile_admission_test.rs` | Controller | Inventory table 1 | — |
| `external_provider_supervisor/tests/restore_recovery/recovered_admission_test.rs` | Mixed | Inventory table 1 | — |
| `external_provider_supervisor/tests/restore_recovery/refusal_answers_test.rs` | Mixed | Inventory table 1 | — |
| `external_provider_supervisor/tests/restore_recovery/restore_readback_test.rs` | Mixed | Inventory table 1 | — |
| `external_provider_supervisor/tests/restore_recovery/shutdown_drain_test.rs` | Controller | Inventory table 1 | — |
| `external_provider_supervisor/tests/restore_recovery/terminal_blocker_test.rs` | Controller | Inventory table 1 | — |
| `external_provider_supervisor/tests/restore_recovery/writer_admission_test.rs` | Controller | Inventory table 1 | — |
| `external_provider_supervisor/tests/restore_recovery_test.rs` | Controller | Inventory table 1 | — |
| `external_provider_supervisor/tests/setting_work_interest_test.rs` | Mixed | Inventory table 1 | — |
| `external_provider_supervisor/tests/steer_work_receipt_test.rs` | ACP | Inventory table 1 | — |
| `external_provider_supervisor/tests/steered_input_join_test.rs` | Mixed | Inventory table 1 | — |
| `external_provider_supervisor/tests/uncertainty_admission_test.rs` | Mixed | Inventory table 1 | — |
| `external_provider_supervisor/tests/work_offer_admission_test.rs` | Mixed | Inventory table 1 | — |
| `global_claude_executable.rs` | Host | Brief default for unlisted files | yes |
| `host_configuration.rs` | Host | Brief default for unlisted files | yes |
| `host_manifest_publication_tests.rs` | Host | Brief default for unlisted files | — |
| `host_port_selection.rs` | Host | Brief default for unlisted files | yes |
| `host_replacement_activation.rs` | Host | Brief default for unlisted files | yes |
| `host_request_policy.rs` | Controller | Brief override | yes |
| `host_restart_preflight.rs` | Host | Brief default for unlisted files | yes |
| `host_singleton_authority.rs` | Host | Brief default for unlisted files | yes |
| `lib.rs` | Host | Inventory table 1 | yes |
| `lifecycle_owner.rs` | Host | Brief default for unlisted files | yes |
| `lifecycle_owner/collaboration_lifecycle.rs` | Host | Brief default for unlisted files | yes |
| `lifecycle_owner/host_restart_admission_tests.rs` | Host | Brief default for unlisted files | — |
| `lifecycle_owner/lifecycle_convergence.rs` | Host | Brief default for unlisted files | yes |
| `lifecycle_owner/request_admission.rs` | Host | Brief default for unlisted files | yes |
| `lifecycle_owner/retained_lifecycle.rs` | Host | Brief default for unlisted files | yes |
| `lifecycle_owner/startup_convergence.rs` | Host | Brief default for unlisted files | yes |
| `lifecycle_owner/startup_convergence_test.rs` | Host | Brief default for unlisted files | — |
| `lifecycle_owner/startup_diagnostic_tests.rs` | Host | Brief default for unlisted files | — |
| `lifecycle_owner/status_observation.rs` | Host | Brief default for unlisted files | yes |
| `lifecycle_owner/tailnet_failure_tests.rs` | Host | Brief default for unlisted files | — |
| `lifecycle_owner/update_activation.rs` | Host | Brief default for unlisted files | yes |
| `lifecycle_owner_test.rs` | Host | Brief default for unlisted files | — |
| `lifecycle_state.rs` | Host | Brief default for unlisted files | yes |
| `lifecycle_telemetry.rs` | Host | Brief default for unlisted files | yes |
| `live_session_ownership_check.rs` | Host | Brief default for unlisted files | yes |
| `login_reload_outcome.rs` | Host | Brief default for unlisted files | yes |
| `managed_app_server.rs` | Host | Brief default for unlisted files | yes |
| `managed_app_server_schema_test.rs` | Host | Brief default for unlisted files | — |
| `native_schema_cache.rs` | Host | Brief default for unlisted files | yes |
| `operation_machines/custody_machine.rs` | Host | Brief default for unlisted files | yes |
| `operation_machines/custody_machine_test.rs` | Host | Brief default for unlisted files | — |
| `operation_machines/mod.rs` | Host | Brief default for unlisted files | yes |
| `operation_machines/operation_record_machine.rs` | Host | Brief default for unlisted files | yes |
| `operation_machines/operation_record_machine_test.rs` | Host | Brief default for unlisted files | — |
| `operation_machines/uncertainty_cell_machine.rs` | Host | Brief default for unlisted files | yes |
| `operation_machines/uncertainty_cell_machine_test.rs` | Host | Brief default for unlisted files | — |
| `operator_connection.rs` | Host | Brief default for unlisted files | yes |
| `operator_messages.rs` | Host | Brief default for unlisted files | yes |
| `owned_router.rs` | Host | Brief default for unlisted files | yes |
| `owner_identity_resolution.rs` | Host | Brief default for unlisted files | yes |
| `port_configuration.rs` | Host | Brief default for unlisted files | yes |
| `process_group_child.rs` | Host | Brief default for unlisted files | yes |
| `provider_acp_delivery_route.rs` | ACP | Inventory table 1 | yes |
| `provider_acp_delivery_route/native_result.rs` | ACP | Inventory table 1 | yes |
| `provider_acp_delivery_route/provider_active_turn_cancel.rs` | ACP | Inventory table 1 | yes |
| `provider_acp_delivery_route/provider_content_commands.rs` | ACP | Inventory table 1 | yes |
| `provider_acp_delivery_route/provider_delivery_request.rs` | ACP | Inventory table 1 | yes |
| `provider_acp_delivery_route/session_delivery_route.rs` | ACP | Inventory table 1 | yes |
| `provider_acp_restore_seam_test.rs` | ACP | Inventory table 1 | — |
| `provider_acp_route_claim.rs` | ACP | Inventory table 1 | yes |
| `provider_acp_session_loading.rs` | ACP | Inventory table 1 | yes |
| `provider_acp_session_loading_test.rs` | ACP | Inventory table 1 | — |
| `provider_cache_warm.rs` | Mixed | Inventory table 1 | yes |
| `provider_cache_warm/cache_warm_machine.rs` | Claude on ACP | Inventory table 1 | yes |
| `provider_cache_warm/cache_warm_machine_test.rs` | Controller | Inventory table 1 | — |
| `provider_cache_warm/supervisor_submitter.rs` | Mixed | Inventory table 1 | yes |
| `provider_cache_warm_test.rs` | Controller | Inventory table 1 | — |
| `provider_create_result.rs` | Mixed | Inventory table 1 | yes |
| `provider_model_catalog.rs` | Controller | Inventory table 1 | yes |
| `provider_model_catalog_adapter.rs` | Host | Inventory table 1 | yes |
| `provider_model_catalog_test.rs` | Controller | Inventory table 1 | — |
| `provider_operation_custody.rs` | Controller | Inventory table 1 | yes |
| `provider_operation_custody_test.rs` | Controller | Inventory table 1 | — |
| `provider_operation_settlement.rs` | Mixed | Inventory table 1 | yes |
| `provider_queue_operation_registry.rs` | Controller | Inventory table 1 | yes |
| `provider_queue_operation_registry_test.rs` | Controller | Inventory table 1 | — |
| `provider_session_command_port.rs` | Mixed | Inventory table 1 | yes |
| `provider_session_command_port_acp_failure_test.rs` | ACP | Inventory table 1 | — |
| `provider_session_command_port_literal_steer_test.rs` | Mixed | Inventory table 1 | — |
| `provider_session_command_port_node_tap_test.rs` | ACP | Inventory table 1 | — |
| `provider_session_command_port_prompt_admission_test.rs` | Mixed | Inventory table 1 | — |
| `provider_session_command_port_prompt_tool_test.rs` | Mixed | Inventory table 1 | — |
| `provider_session_command_port_steer_admission_test.rs` | Mixed | Inventory table 1 | — |
| `provider_session_command_port_test.rs` | Controller | Inventory table 1 | — |
| `provider_session_command_port_turn_follow_up_test.rs` | Mixed | Inventory table 1 | — |
| `provider_session_command_port_wait_recheck_test.rs` | Mixed | Inventory table 1 | — |
| `provider_session_scratch.rs` | Host | Brief default for unlisted files | yes |
| `provider_session_scratch_test.rs` | Host | Brief default for unlisted files | — |
| `provider_session_setup.rs` | Mixed | Inventory table 1 | yes |
| `provider_session_setup_test.rs` | Mixed | Inventory table 1 | — |
| `provider_settings_section.rs` | Host | Inventory table 1 | yes |
| `provider_settings_section_test.rs` | Host | Inventory table 1 | — |
| `provider_startup_composition.rs` | Host | Inventory table 1 | yes |
| `provider_startup_composition_test.rs` | Host | Inventory table 1 | — |
| `provider_startup_model_picker_test.rs` | Host | Inventory table 1 | — |
| `provider_test_support.rs` | Host | Inventory table 1 | — |
| `provider_work_roots.rs` | Claude on ACP | Inventory table 1 | yes |
| `provider_work_roots/router-work-roots-hook.ts` | Claude on ACP | Inventory table 1 | — |
| `provider_work_roots_test.rs` | Claude on ACP | Inventory table 1 | — |
| `recipient_authority_admission_test.rs` | Host | Brief default for unlisted files | — |
| `recipient_codex_admission_test.rs` | Host | Brief default for unlisted files | — |
| `recipient_codex_holder_test.rs` | Host | Brief default for unlisted files | — |
| `recipient_codex_inventory.rs` | Host | Brief default for unlisted files | yes |
| `recipient_native_list_fixture_test.rs` | Host | Brief default for unlisted files | — |
| `recipient_provider_owner_test.rs` | Host | Brief default for unlisted files | — |
| `recipient_session_inventory.rs` | Host | Brief default for unlisted files | yes |
| `recipient_session_inventory_test.rs` | Host | Brief default for unlisted files | — |
| `recipient_terminal_inventory.rs` | Host | Brief default for unlisted files | yes |
| `recipient_terminal_inventory_test.rs` | Host | Brief default for unlisted files | — |
| `remote_access.rs` | Host | Brief default for unlisted files | yes |
| `router_compatibility.rs` | Host | Brief default for unlisted files | yes |
| `router_credential_migration.rs` | Host | Brief default for unlisted files | yes |
| `router_executable_observation.rs` | Host | Brief default for unlisted files | yes |
| `router_executable_observation_test.rs` | Host | Brief default for unlisted files | — |
| `router_settings.rs` | Host | Brief default for unlisted files | yes |
| `router_settings_test.rs` | Host | Brief default for unlisted files | — |
| `session_close_evidence.rs` | Host | Brief default for unlisted files | yes |
| `session_close_evidence_test.rs` | Host | Brief default for unlisted files | — |
| `session_message_route_composition.rs` | Host | Brief default for unlisted files | yes |
| `session_owner_calls.rs` | Controller | Inventory table 1 | yes |
| `session_owner_delivery_evidence.rs` | Controller | Inventory table 1 | yes |
| `session_owner_door.rs` | Mixed | Inventory table 1 | yes |
| `session_owner_door_creation.rs` | Controller | Inventory table 1 | yes |
| `session_owner_door_recovery.rs` | Controller | Inventory table 1 | yes |
| `session_owner_door_test.rs` | Mixed | Inventory table 1 | — |
| `session_owner_execution.rs` | Controller | Inventory table 1 | yes |
| `session_owner_execution_lifecycle.rs` | Controller | Inventory table 1 | yes |
| `session_owner_ingress.rs` | Controller | Brief override | yes |
| `session_owner_lifecycle_reports.rs` | Controller | Inventory table 1 | yes |
| `session_owner_notice.rs` | Controller | Inventory table 1 | yes |
| `session_owner_preparation_fixture.rs` | Host | Inventory table 1 | — |
| `session_owner_publication.rs` | Mixed | Inventory table 1 | yes |
| `session_owner_registry.rs` | Mixed | Inventory table 1 | yes |
| `session_owner_registry_close_test.rs` | Controller | Inventory table 1 | — |
| `session_owner_registry_publication_test.rs` | Controller | Inventory table 1 | — |
| `session_owner_registry_test.rs` | Mixed | Inventory table 1 | — |
| `session_owner_scripted_activation_test.rs` | Controller | Inventory table 1 | — |
| `session_owner_scripted_callback_test.rs` | Controller | Inventory table 1 | — |
| `session_owner_scripted_competing_loss_test.rs` | Controller | Inventory table 1 | — |
| `session_owner_scripted_harness_loss_test_support.rs` | Controller | Inventory table 1 | — |
| `session_owner_scripted_harness_test.rs` | Controller | Inventory table 1 | — |
| `session_owner_scripted_harness_test_support.rs` | Controller | Inventory table 1 | — |
| `session_owner_scripted_harness_work_test_support.rs` | Controller | Inventory table 1 | — |
| `session_owner_scripted_recovery_test.rs` | Controller | Inventory table 1 | — |
| `session_owner_scripted_replay_test.rs` | Controller | Inventory table 1 | — |
| `session_owner_storage.rs` | Controller | Inventory table 1 | yes |
| `session_owner_work_refusal_test.rs` | Mixed | Inventory table 1 | — |
| `session_store_dispatch.rs` | Host | Brief default for unlisted files | yes |
| `session_store_lane.rs` | Controller | Inventory table 1 | yes |
| `session_store_lane_test.rs` | Controller | Inventory table 1 | — |
| `tailscale_exposure.rs` | Host | Brief default for unlisted files | yes |
| `tailscale_exposure/mcp_readiness.rs` | Host | Brief default for unlisted files | yes |
| `tailscale_exposure/mcp_readiness_tests.rs` | Host | Brief default for unlisted files | — |
| `tailscale_exposure/tests.rs` | Host | Brief default for unlisted files | — |
| `tailscale_process.rs` | Host | Brief default for unlisted files | yes |
| `tailscale_process/tests.rs` | Host | Brief default for unlisted files | — |
| `tailscale_status.rs` | Host | Brief default for unlisted files | yes |

## Graph receipts and coverage

Run with `cargo-modules 0.28.0`. No cfg-test selector, no item filters, and no extern filters. Owns edges are retained only in the raw files; only DOT uses edges enter the tables.

| Requested view | Command | Exit | Raw graph | Unique node IDs | Unique uses edges |
| --- | --- | --- | --- | --- | --- |
| Product | `cargo modules dependencies -p codex-router-host --lib` | 0 | [product.dot](product.dot) | 2840 | 9993 |
| test-support | `cargo modules dependencies -p codex-router-host --lib --features test-support` | 0 | [test-support.dot](test-support.dot) | 2840 | 9993 |

The two files are byte-identical. The nominal product graph contains `codex_router_host::provider_test_support::bind_scripted_provider`, which is reached through the feature-or-test declaration at `lib.rs:37–38`, and `ExternalProviderRuntime::initialize_with_fixture_clock` is present despite its strict test-support gate at `external_provider_runtime.rs:394–395`. The Host manifest lists its own dev-dependency with test-support and runtime-test-support. The tool disables cfg(test), and its output here still contains feature-gated test support. Product-only tables and counts are unavailable from this run. The tables below use the graph emitted for the explicit test-support command.

cargo-modules 0.28.0 resolves module-scope definitions and walks parameter/return and field types. Its function walker stops after signature types. Trait interiors, enum variant declarations and constant declaration nodes are absent from the relevant builder walks. Foreign nodes carry the visibility label external without the declared visibility. The raw node ID is a canonical path with no source span. These tables describe emitted uses edges. Counts are limited to observed rows with identifiable physical paths, with unresolved endpoints retained separately.

For an example of the distinction, `external_provider_runtime.rs:534–543` names the ACP provider constructor only inside `HarnessConnection::session_provider`. Resolving its signature types leaves that constructor call outside the graph. `provider_startup_composition.rs:288` calls `runtime.into_binding(identity)`. The graph has the method node and its owns edge, with zero uses edges targeting that method. DOT gives `ExternalProviderSupervisor::drain_fixture_operation_tasks` the supervisor type’s canonical path, while its actual impl is in `external_provider_supervisor/supervisor_named_points.rs:16`. The script reads Rust mod declarations and uniquely matching explicit impl declarations only to map those graph IDs to physical files. It does not extract dependency edges from Rust text. Multiple possible impl files, macro-expanded methods without a declaration span and other ambiguous locations remain unresolved.

## Test-support graph

### 1. Out of the controller

Rows include the target class and all file-attributed controller users. A mod row is a module-level use. A foreign row gives its declaring crate and the emitted visibility label.

| Used graph item | Declaring file or crate | Class | Kind | Visibility | Controller files using it |
| --- | --- | --- | --- | --- | --- |
| `acp_client_runtime::provider_behavior::ProviderTurnInput` | `acp_client_runtime` | acp_client_runtime | enum | external | `external_provider_supervisor/harness_connection.rs` |
| `acp_client_runtime::provider_client_contract::ExternalProviderApprovalRefusalReason` | `acp_client_runtime` | acp_client_runtime | enum | external | `external_provider_supervisor/harness_connection.rs` |
| `acp_client_runtime::provider_client_contract::ExternalProviderRuntimeError` | `acp_client_runtime` | acp_client_runtime | enum | external | `external_provider_supervisor/harness_connection.rs` |
| `acp_client_runtime::session_owner_task::OwnerCallerWakes` | `acp_client_runtime` | acp_client_runtime | struct | external | `session_owner_calls.rs`<br>`session_owner_door_creation.rs`<br>`session_owner_execution.rs` |
| `acp_client_runtime::session_owner_task::OwnerCompletion` | `acp_client_runtime` | acp_client_runtime | struct | external | `session_owner_calls.rs`<br>`session_owner_delivery_evidence.rs`<br>`session_owner_door_creation.rs` |
| `acp_client_runtime::session_owner_task::OwnerCompletionPort` | `acp_client_runtime` | acp_client_runtime | struct | external | `session_owner_door_creation.rs`<br>`session_owner_execution.rs`<br>`session_owner_execution_lifecycle.rs`<br>`session_owner_lifecycle_reports.rs`<br>`session_owner_storage.rs` |
| `acp_client_runtime::session_owner_task::OwnerTaskError` | `acp_client_runtime` | acp_client_runtime | enum | external | `session_owner_door_creation.rs`<br>`session_owner_execution.rs`<br>`session_owner_execution_lifecycle.rs`<br>`session_owner_lifecycle_reports.rs`<br>`session_owner_storage.rs` |
| `acp_client_runtime::session_owner_task::SessionOwnerHandle` | `acp_client_runtime` | acp_client_runtime | struct | external | `session_owner_lifecycle_reports.rs` |
| `acp_client_runtime::session_owner_task::SessionOwnerPorts` | `acp_client_runtime` | acp_client_runtime | trait | external | `session_owner_door_creation.rs`<br>`session_owner_execution.rs` |
| `acp_client_runtime::session_owner_task::SessionOwnerTask` | `acp_client_runtime` | acp_client_runtime | struct | external | `session_owner_door_recovery.rs` |
| `codex_router_host::binding_dispatch_permit::BindingUncertainty` | `binding_dispatch_permit.rs` | Host | struct | pub(crate) | `external_provider_supervisor/provider_operation_admission.rs`<br>`external_provider_supervisor/provider_operation_index.rs`<br>`session_store_lane.rs` |
| `codex_router_host::binding_dispatch_permit::LiveDispatchConflict` | `binding_dispatch_permit.rs` | Host | struct | pub(crate) | `external_provider_supervisor/provider_operation_index.rs` |
| `codex_router_host::binding_dispatch_permit::UnknownRecovery` | `binding_dispatch_permit.rs` | Host | enum | pub | `session_owner_storage.rs`<br>`session_store_lane.rs` |
| `codex_router_host::binding_dispatch_permit::lock` | `binding_dispatch_permit.rs` | Host | fn | pub(crate) | `session_store_lane.rs` |
| `codex_router_host::operation_machines::custody_machine::Custodian` | `operation_machines/custody_machine.rs` | Host | enum | pub(crate) | `provider_operation_custody.rs` |
| `codex_router_host::operation_machines::custody_machine::CustodyEffect` | `operation_machines/custody_machine.rs` | Host | enum | pub(crate) | `provider_operation_custody.rs` |
| `codex_router_host::operation_machines::custody_machine::CustodyEnd` | `operation_machines/custody_machine.rs` | Host | enum | pub(crate) | `external_provider_supervisor/provider_operation_admission.rs`<br>`external_provider_supervisor/provider_operation_finish.rs`<br>`external_provider_supervisor/provider_operation_handoff.rs`<br>`external_provider_supervisor/provider_operation_index.rs`<br>`provider_operation_custody.rs`<br>`session_store_lane.rs` |
| `codex_router_host::operation_machines::custody_machine::CustodyEvent` | `operation_machines/custody_machine.rs` | Host | enum | pub(crate) | `provider_operation_custody.rs` |
| `codex_router_host::operation_machines::custody_machine::OperationCustody` | `operation_machines/custody_machine.rs` | Host | enum | pub(crate) | `provider_operation_custody.rs` |
| `codex_router_host::operation_machines::custody_machine::OperationCustodyMachine` | `operation_machines/custody_machine.rs` | Host | struct | pub(crate) | `provider_operation_custody.rs` |
| `codex_router_host::operation_machines::operation_record_machine::AttemptEnding` | `operation_machines/operation_record_machine.rs` | Host | enum | pub | `external_provider_supervisor/provider_operation_handoff.rs`<br>`external_provider_supervisor/provider_operation_index.rs` |
| `codex_router_host::operation_machines::operation_record_machine::DispatchAttempt` | `operation_machines/operation_record_machine.rs` | Host | struct | pub | `external_provider_supervisor/provider_operation_index.rs`<br>`provider_operation_custody.rs` |
| `codex_router_host::operation_machines::operation_record_machine::OperationRecord` | `operation_machines/operation_record_machine.rs` | Host | enum | pub | `external_provider_supervisor/provider_operation_index.rs`<br>`provider_operation_custody.rs` |
| `codex_router_host::operation_machines::operation_record_machine::OperationRecordEvent` | `operation_machines/operation_record_machine.rs` | Host | enum | pub | `external_provider_supervisor/provider_operation_index.rs`<br>`provider_operation_custody.rs` |
| `codex_router_host::operation_machines::operation_record_machine::OperationRecordMachine` | `operation_machines/operation_record_machine.rs` | Host | struct | pub | `external_provider_supervisor/provider_operation_index.rs`<br>`provider_operation_custody.rs` |
| `codex_router_host::provider_work_roots::ProviderWorkRoots` | `provider_work_roots.rs` | Claude on ACP | struct | pub(crate) | `session_owner_door_creation.rs`<br>`session_owner_door_recovery.rs`<br>`session_owner_execution.rs` |
| `codex_router_host::session_close_evidence::classify_close` | `session_close_evidence.rs` | Host | const fn | pub | `session_owner_storage.rs` |
| `codex_router_host::session_store_lane::dispatch::LaneDispatchKind` | `session_store_dispatch.rs` | Host | enum | pub(crate) | `session_owner_storage.rs`<br>`session_store_lane.rs` |
| `codex_router_host::session_store_lane::dispatch::LaneDispatchOffer` | `session_store_dispatch.rs` | Host | struct | pub(super) | `session_store_lane.rs` |
| `codex_router_host::session_store_lane::dispatch::LaneDispatchWrite` | `session_store_dispatch.rs` | Host | struct | pub(super) | `session_store_lane.rs` |

### 2. Into the controller

| Used graph item | Declaring file | Kind | Visibility | Using files and classes |
| --- | --- | --- | --- | --- |
| `codex_router_host::external_provider_approval_context::ExternalProviderApprovalContext` | `external_provider_approval_context.rs` | struct | pub | `external_provider_runtime.rs` (ACP)<br>`lib.rs` (Host) |
| `codex_router_host::external_provider_supervisor::harness_connection` | `external_provider_supervisor/harness_connection.rs` | mod | pub(self) | `external_provider_runtime.rs` (ACP) |
| `codex_router_host::external_provider_supervisor::harness_connection::ConnectionShutdown` | `external_provider_supervisor/harness_connection.rs` | enum | pub | `external_provider_runtime.rs` (ACP)<br>`lib.rs` (Host) |
| `codex_router_host::external_provider_supervisor::harness_connection::ExternalProviderBinding` | `external_provider_supervisor/harness_connection.rs` | struct | pub | `external_provider_runtime.rs` (ACP)<br>`lib.rs` (Host) |
| `codex_router_host::external_provider_supervisor::harness_connection::HarnessConnection` | `external_provider_supervisor/harness_connection.rs` | trait | pub | `external_provider_runtime.rs` (ACP)<br>`lib.rs` (Host) |
| `codex_router_host::external_provider_supervisor::provider_operation_index` | `external_provider_supervisor/provider_operation_index.rs` | mod | pub(self) | `lib.rs` (Host) |
| `codex_router_host::host_request_policy::HostRequestPayloads` | `host_request_policy.rs` | type | pub(crate) | `external_provider_runtime.rs` (ACP) |
| `codex_router_host::host_request_policy::HostRequestPolicy` | `host_request_policy.rs` | struct | pub(crate) | `external_provider_runtime.rs` (ACP) |
| `codex_router_host::provider_operation_custody::CancelledPromptIdentity` | `provider_operation_custody.rs` | struct | pub(crate) | `binding_dispatch_permit.rs` (Host) |
| `codex_router_host::provider_operation_custody::LaneCustodyLookup` | `provider_operation_custody.rs` | type | pub(crate) | `binding_dispatch_permit.rs` (Host) |
| `codex_router_host::provider_operation_custody::LaneWriteCustody` | `provider_operation_custody.rs` | struct | pub(crate) | `binding_dispatch_permit.rs` (Host)<br>`session_store_dispatch.rs` (Host) |
| `codex_router_host::provider_operation_custody::LatePromptRepairAuthority` | `provider_operation_custody.rs` | struct | pub(crate) | `binding_dispatch_permit.rs` (Host) |
| `codex_router_host::provider_operation_custody::LatePromptRepairLookup` | `provider_operation_custody.rs` | type | pub(crate) | `binding_dispatch_permit.rs` (Host) |
| `codex_router_host::provider_queue_operation_registry::ProviderQueueCancellationError` | `provider_queue_operation_registry.rs` | enum | pub | `lib.rs` (Host)<br>`provider_acp_delivery_route.rs` (ACP) |
| `codex_router_host::provider_queue_operation_registry::ProviderQueuedInput` | `provider_queue_operation_registry.rs` | struct | pub | `lib.rs` (Host)<br>`provider_acp_delivery_route.rs` (ACP)<br>`provider_acp_delivery_route/provider_content_commands.rs` (ACP) |
| `codex_router_host::session_owner_calls::InputAcceptance` | `session_owner_calls.rs` | enum | pub | `external_provider_supervisor/provider_notice_delivery.rs` (ACP)<br>`provider_acp_delivery_route/provider_content_commands.rs` (ACP) |
| `codex_router_host::session_owner_ingress::SessionOwnerIngress` | `session_owner_ingress.rs` | struct | pub(crate) | `external_provider_runtime.rs` (ACP) |
| `codex_router_host::session_owner_lifecycle_reports::SessionHarnessProvider` | `session_owner_lifecycle_reports.rs` | type | pub(crate) | `external_provider_runtime.rs` (ACP) |
| `codex_router_host::session_owner_notice::NoticePlacement` | `session_owner_notice.rs` | enum | pub(crate) | `external_provider_supervisor/provider_notice_delivery.rs` (ACP) |
| `codex_router_host::session_owner_notice::NoticeRun` | `session_owner_notice.rs` | struct | pub(crate) | `external_provider_supervisor/provider_notice_delivery.rs` (ACP) |
| `codex_router_host::session_owner_notice::NoticeWriterTake` | `session_owner_notice.rs` | struct | pub(crate) | `external_provider_supervisor/provider_notice_delivery.rs` (ACP) |
| `codex_router_host::session_owner_notice::notice_waits_for_session` | `session_owner_notice.rs` | fn | pub(crate) | `external_provider_supervisor/provider_notice_delivery.rs` (ACP) |
| `codex_router_host::session_store_lane::LaneRequest` | `session_store_lane.rs` | enum | pub(self) | `session_store_dispatch.rs` (Host) |
| `codex_router_host::session_store_lane::LaneState` | `session_store_lane.rs` | struct | pub(self) | `session_store_dispatch.rs` (Host) |
| `codex_router_host::session_store_lane::MarkedInput` | `session_store_lane.rs` | struct | pub | `session_store_dispatch.rs` (Host) |
| `codex_router_host::session_store_lane::SessionStoreLane` | `session_store_lane.rs` | struct | pub | `session_store_dispatch.rs` (Host) |
| `codex_router_host::session_store_lane::SessionStoreLaneWriter` | `session_store_lane.rs` | struct | pub(self) | `session_store_dispatch.rs` (Host) |
| `codex_router_host::session_store_lane::SessionStoreOfferError` | `session_store_lane.rs` | enum | pub | `session_store_dispatch.rs` (Host) |
| `codex_router_host::session_store_lane::SessionStoreSettlement` | `session_store_lane.rs` | enum | pub | `session_store_dispatch.rs` (Host) |
| `codex_router_host::session_store_lane::SessionStoreTicket` | `session_store_lane.rs` | struct | pub | `session_store_dispatch.rs` (Host) |
| `codex_router_host::session_store_lane::SessionStoreWrite` | `session_store_lane.rs` | enum | pub | `session_store_dispatch.rs` (Host) |

### 3. Mixed files

The graph cannot inventory every declaration and every body use needed for the prescribed would-move condition. That classification stops here. For each mixed file below, this is the observable projection: emitted item IDs that map to the file and the classes of their recorded outgoing and incoming uses. A dash is an empty recorded edge set.

#### `external_provider_prompt_projection_test.rs`

No emitted item with a mapped declaration file in this graph.

#### `external_provider_runtime_initialization_test.rs`

No emitted item with a mapped declaration file in this graph.

#### `external_provider_supervisor.rs`

| Emitted item | Kind | Recorded uses classes | Recorded using classes |
| --- | --- | --- | --- |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor` | struct | Controller, Mixed, Other extern | ACP, Controller, Host, Mixed, Unknown Host file |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::cancel_waiting_owner_inputs` | async fn | Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::clock` | fn | Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::has_binding` | fn | Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::inspect_record` | async fn | Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::install_owner_snapshot_observer` | fn | Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::live_operation_ids` | fn | Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::new_with_session_tokens` | fn | Controller, Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::observed_capabilities` | fn | Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::owner_door` | fn | Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::owner_session_activity` | fn | Mixed, Other extern, acp_client_runtime | — |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::owner_session_catalog` | async fn | Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::owner_session_snapshot` | fn | Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::prepare_operation` | async fn | Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::provider_kind_for` | fn | Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::queued_operation_registry` | fn | Controller, Mixed | — |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::retain_operation` | fn | Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::retained_restore_settlement` | async fn | Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::runtime_binding` | fn | Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::session_capabilities` | async fn | Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::session_owner_for` | fn | Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::set_work_roots` | fn | Claude on ACP, Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::shutdown` | async fn | Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::spawn_operation` | fn | Controller, Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::spawn_operation_for_handoff` | fn | Controller, Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::subscribe_completions` | fn | Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::work_roots_for` | fn | Claude on ACP, Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::PreparedOperation` | enum | Controller, Other extern | Controller, Mixed |
| `codex_router_host::external_provider_supervisor::RuntimeBinding` | struct | Controller, Mixed, Other extern | Mixed |
| `codex_router_host::external_provider_supervisor::SupervisorInner` | struct | Controller, Mixed, Other extern | Controller, Mixed |
| `codex_router_host::external_provider_supervisor::SupervisorInner::finish_late_write` | fn | Controller, Host, Mixed | — |
| `codex_router_host::external_provider_supervisor::SupervisorInner::now_ms` | fn | Mixed | — |
| `codex_router_host::external_provider_supervisor::SupervisorInner::publish_result` | async fn | Controller, Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::SupervisorInner::record_settings_catalog` | async fn | Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::SupervisorInner::wake_operation_eligibility` | fn | Controller, Mixed | — |
| `codex_router_host::external_provider_supervisor::admitted_submission` | fn | Other extern | Controller, Mixed |
| `codex_router_host::external_provider_supervisor::existing_submission` | fn | Other extern | Controller, Mixed |
| `codex_router_host::external_provider_supervisor::failure` | fn | Other extern | Controller, Mixed |
| `codex_router_host::external_provider_supervisor::failure_with_provider_code` | fn | Other extern | Mixed |
| `codex_router_host::external_provider_supervisor::operation_store_deadline_failed` | fn | Other extern | Mixed |
| `codex_router_host::external_provider_supervisor::snapshot_failure` | fn | Other extern | Controller, Mixed |
| `codex_router_host::external_provider_supervisor::unavailable_failure` | fn | Other extern | Controller, Mixed |

#### `external_provider_supervisor/failure_projection_test.rs`

No emitted item with a mapped declaration file in this graph.

#### `external_provider_supervisor/provider_conversation_backend.rs`

| Emitted item | Kind | Recorded uses classes | Recorded using classes |
| --- | --- | --- | --- |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::binding` | fn | Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::cancel` | fn | Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::close` | fn | Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::create` | fn | Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::inspect_session` | fn | Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::load` | fn | Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::lookup_existing` | fn | Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::prompt` | fn | Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::reconcile` | fn | Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::resume` | fn | Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::settings_accept` | fn | Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::settings_set` | fn | Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::show` | fn | Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::wait` | fn | Mixed, Other extern | — |

#### `external_provider_supervisor/provider_conversation_backend_test.rs`

No emitted item with a mapped declaration file in this graph.

#### `external_provider_supervisor/provider_error_category_test.rs`

No emitted item with a mapped declaration file in this graph.

#### `external_provider_supervisor/provider_operation_failure.rs`

| Emitted item | Kind | Recorded uses classes | Recorded using classes |
| --- | --- | --- | --- |
| `codex_router_host::external_provider_supervisor::provider_operation_failure::CorrelatedProviderFailureProps` | struct | Mixed, Other extern | Mixed |
| `codex_router_host::external_provider_supervisor::provider_operation_failure::ProviderErrorReference` | struct | acp_client_runtime | Mixed |
| `codex_router_host::external_provider_supervisor::provider_operation_failure::admission_failure` | fn | Other extern | Controller, Mixed |
| `codex_router_host::external_provider_supervisor::provider_operation_failure::correlated_provider_failure` | fn | Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::provider_operation_failure::format_bounded_advertised_values` | fn | Other extern | — |
| `codex_router_host::external_provider_supervisor::provider_operation_failure::format_bounded_option_label` | fn | Other extern | — |
| `codex_router_host::external_provider_supervisor::provider_operation_failure::invalid_setting_failure` | fn | Other extern, acp_client_runtime | Mixed |
| `codex_router_host::external_provider_supervisor::provider_operation_failure::prompt_runtime_failure` | fn | Other extern, acp_client_runtime | Mixed |
| `codex_router_host::external_provider_supervisor::provider_operation_failure::restore_operation_failure` | fn | Other extern, acp_client_runtime | — |
| `codex_router_host::external_provider_supervisor::provider_operation_failure::runtime_failure` | fn | Other extern, acp_client_runtime | Mixed |

#### `external_provider_supervisor/provider_operation_failure_test.rs`

No emitted item with a mapped declaration file in this graph.

#### `external_provider_supervisor/provider_owner_delivery.rs`

| Emitted item | Kind | Recorded uses classes | Recorded using classes |
| --- | --- | --- | --- |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::submit_evidenced_delivery` | async fn | Controller, Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::submit_existing_turn_steer` | async fn | Controller, Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::submit_owned_notice` | async fn | Controller, Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::submit_owner_delivery_request` | async fn | Controller, Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::submit_owner_delivery_with_notice` | async fn | Controller, Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::submit_queued_on_run` | async fn | Controller, Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::submit_warm_owner_prompt` | async fn | Controller, Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::provider_owner_delivery::DeliveryAdmission` | enum | Controller, Mixed, Other extern | Mixed |
| `codex_router_host::external_provider_supervisor::provider_owner_delivery::ExactTurnSteer` | enum | Other extern | ACP, Mixed |

#### `external_provider_supervisor/provider_owner_operations.rs`

| Emitted item | Kind | Recorded uses classes | Recorded using classes |
| --- | --- | --- | --- |
| `codex_router_host::external_provider_supervisor::provider_owner_operations::cancel` | async fn | Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::provider_owner_operations::close` | async fn | Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::provider_owner_operations::derived_owner_refusal` | fn | Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::provider_owner_operations::owner_failure` | fn | Mixed, Other extern | Mixed |
| `codex_router_host::external_provider_supervisor::provider_owner_operations::restore` | async fn | Mixed, Other extern | — |

#### `external_provider_supervisor/provider_owner_prompt.rs`

| Emitted item | Kind | Recorded uses classes | Recorded using classes |
| --- | --- | --- | --- |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::owner_prompt` | fn | Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::start_admitted_prompt` | async fn | Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::submit_owner_prompt` | fn | Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::provider_owner_prompt::SessionQueuePlan` | enum | Other extern | ACP, Mixed |
| `codex_router_host::external_provider_supervisor::provider_owner_prompt::SessionQueuePlan::run` | fn | Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::provider_owner_prompt::WarmRun` | struct | Other extern | Mixed |
| `codex_router_host::external_provider_supervisor::provider_owner_prompt::explicit_steer_refusal` | fn | Other extern | Mixed |
| `codex_router_host::external_provider_supervisor::provider_owner_prompt::prompt_failure_answer` | async fn | Controller, Other extern | — |
| `codex_router_host::external_provider_supervisor::provider_owner_prompt::retained_prompt` | fn | Controller, Mixed, Other extern | Mixed |

#### `external_provider_supervisor/provider_prompt_contents.rs`

| Emitted item | Kind | Recorded uses classes | Recorded using classes |
| --- | --- | --- | --- |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::prompt_contents` | fn | Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::provider_prompt_contents::PromptBusyPolicy` | enum | Other extern | Mixed |
| `codex_router_host::external_provider_supervisor::provider_prompt_contents::ProviderPromptContentsRequest` | struct | Mixed, Other extern, acp_client_runtime | ACP, Host, Mixed |
| `codex_router_host::external_provider_supervisor::provider_prompt_contents::ProviderPromptContentsRequest::from_prepared_push` | fn | Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::provider_prompt_contents::ProviderPromptContentsRequest::from_prompt_request` | fn | Mixed, Other extern | — |

#### `external_provider_supervisor/provider_session_scratch_test.rs`

No emitted item with a mapped declaration file in this graph.

#### `external_provider_supervisor/provider_settings_control.rs`

| Emitted item | Kind | Recorded uses classes | Recorded using classes |
| --- | --- | --- | --- |
| `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::apply_setting_command` | async fn | Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::provider_settings_control::SettingControlFailure` | enum | Other extern | Mixed |
| `codex_router_host::external_provider_supervisor::provider_settings_control::SettingControlFailure::from` | fn | Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::provider_settings_control::accept` | async fn | Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::provider_settings_control::apply` | async fn | Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::provider_settings_control::authorized_session` | async fn | Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::provider_settings_control::failure` | fn | Other extern | — |
| `codex_router_host::external_provider_supervisor::provider_settings_control::plain_error` | fn | Other extern, acp_client_runtime | — |
| `codex_router_host::external_provider_supervisor::provider_settings_control::result` | fn | Other extern | — |
| `codex_router_host::external_provider_supervisor::provider_settings_control::set` | async fn | Mixed, Other extern | — |
| `codex_router_host::external_provider_supervisor::provider_settings_control::setting_error` | fn | Other extern, acp_client_runtime | — |
| `codex_router_host::external_provider_supervisor::provider_settings_control::snapshot_settings` | fn | Other extern | — |

#### `external_provider_supervisor/session_token_at_creation_test.rs`

No emitted item with a mapped declaration file in this graph.

#### `external_provider_supervisor/supervisor_test.rs`

No emitted item with a mapped declaration file in this graph.

#### `external_provider_supervisor/tests/deferred_uncertainty_admission_test.rs`

No emitted item with a mapped declaration file in this graph.

#### `external_provider_supervisor/tests/owner_skill_queue_test.rs`

No emitted item with a mapped declaration file in this graph.

#### `external_provider_supervisor/tests/reconcile_reservation_test.rs`

No emitted item with a mapped declaration file in this graph.

#### `external_provider_supervisor/tests/restore_recovery/recovered_admission_test.rs`

No emitted item with a mapped declaration file in this graph.

#### `external_provider_supervisor/tests/restore_recovery/refusal_answers_test.rs`

No emitted item with a mapped declaration file in this graph.

#### `external_provider_supervisor/tests/restore_recovery/restore_readback_test.rs`

No emitted item with a mapped declaration file in this graph.

#### `external_provider_supervisor/tests/setting_work_interest_test.rs`

No emitted item with a mapped declaration file in this graph.

#### `external_provider_supervisor/tests/steered_input_join_test.rs`

No emitted item with a mapped declaration file in this graph.

#### `external_provider_supervisor/tests/uncertainty_admission_test.rs`

No emitted item with a mapped declaration file in this graph.

#### `external_provider_supervisor/tests/work_offer_admission_test.rs`

No emitted item with a mapped declaration file in this graph.

#### `provider_cache_warm.rs`

| Emitted item | Kind | Recorded uses classes | Recorded using classes |
| --- | --- | --- | --- |
| `codex_router_host::provider_cache_warm::ProviderCacheWarm` | struct | Mixed, Other extern | Host, Mixed |
| `codex_router_host::provider_cache_warm::ProviderCacheWarm::for_provider` | fn | Host, Mixed, Other extern | — |
| `codex_router_host::provider_cache_warm::ProviderCacheWarm::observe` | fn | Mixed, Other extern | — |
| `codex_router_host::provider_cache_warm::ProviderCacheWarm::observe_live_event` | fn | Mixed, Other extern | — |
| `codex_router_host::provider_cache_warm::ProviderCacheWarm::shutdown` | async fn | Mixed, Other extern | — |
| `codex_router_host::provider_cache_warm::SessionWarmCell` | struct | Claude on ACP, Mixed, Other extern | Mixed |
| `codex_router_host::provider_cache_warm::SessionWarmCell::disarm` | fn | Mixed | — |
| `codex_router_host::provider_cache_warm::WarmInner` | struct | Claude on ACP, Mixed, Other extern | Mixed |
| `codex_router_host::provider_cache_warm::WarmInner::apply` | fn | Claude on ACP, Mixed, Other extern | — |
| `codex_router_host::provider_cache_warm::WarmInner::arm_timer` | fn | Mixed, Other extern | — |
| `codex_router_host::provider_cache_warm::WarmInner::cell` | fn | Mixed, Other extern | — |
| `codex_router_host::provider_cache_warm::WarmInner::run_timer` | async fn | Mixed, Other extern | — |
| `codex_router_host::provider_cache_warm::WarmPromptFuture` | type | Mixed, Other extern | Mixed |
| `codex_router_host::provider_cache_warm::WarmPromptRefused` | struct | — | Mixed |
| `codex_router_host::provider_cache_warm::WarmPromptSubmitter` | trait | — | Mixed |
| `codex_router_host::provider_cache_warm::compose_provider_cache_warm` | fn | Host, Mixed, Other extern | — |
| `codex_router_host::provider_cache_warm::lock` | fn | Other extern | — |
| `codex_router_host::provider_cache_warm::machine_instant` | fn | Other extern | — |

#### `provider_cache_warm/supervisor_submitter.rs`

| Emitted item | Kind | Recorded uses classes | Recorded using classes |
| --- | --- | --- | --- |
| `codex_router_host::provider_cache_warm::supervisor_submitter::SupervisorWarmPromptSubmitter` | struct | Mixed, Other extern | Mixed |
| `codex_router_host::provider_cache_warm::supervisor_submitter::SupervisorWarmPromptSubmitter::new` | fn | Mixed, Other extern | — |
| `codex_router_host::provider_cache_warm::supervisor_submitter::SupervisorWarmPromptSubmitter::submit_warm_prompt` | fn | Mixed, Other extern | — |

#### `provider_create_result.rs`

| Emitted item | Kind | Recorded uses classes | Recorded using classes |
| --- | --- | --- | --- |
| `codex_router_host::provider_create_result::ProviderCreatedOwnerSetup` | struct | Other extern, acp_client_runtime | Mixed |
| `codex_router_host::provider_create_result::invalid_setting` | fn | Other extern, acp_client_runtime | — |
| `codex_router_host::provider_create_result::project_owner_create` | fn | Controller, Mixed, Other extern, acp_client_runtime | Mixed |
| `codex_router_host::provider_create_result::provider_create_failure` | fn | Controller, acp_client_runtime | — |
| `codex_router_host::provider_create_result::provider_created_setup` | fn | Controller, Mixed | — |

#### `provider_operation_settlement.rs`

| Emitted item | Kind | Recorded uses classes | Recorded using classes |
| --- | --- | --- | --- |
| `codex_router_host::provider_operation_settlement::ProviderOperationCompletion` | enum | Other extern | Controller, Mixed |
| `codex_router_host::provider_operation_settlement::created_session_resume_inputs` | fn | Other extern | — |
| `codex_router_host::provider_operation_settlement::effective_settings` | fn | Other extern | Mixed |
| `codex_router_host::provider_operation_settlement::optional_message_text` | fn | Other extern | Mixed |
| `codex_router_host::provider_operation_settlement::persist_provider_success` | async fn | Other extern | — |
| `codex_router_host::provider_operation_settlement::provider_applied_setting` | fn | Other extern | Mixed |
| `codex_router_host::provider_operation_settlement::provider_auto_realization` | const fn | Other extern, acp_client_runtime | — |
| `codex_router_host::provider_operation_settlement::provider_failed_setting` | fn | Other extern | Mixed |
| `codex_router_host::provider_operation_settlement::provider_fast_state` | fn | Other extern | — |
| `codex_router_host::provider_operation_settlement::provider_mode_reason` | const fn | Other extern | — |
| `codex_router_host::provider_operation_settlement::provider_not_applied_setting` | fn | Other extern | — |
| `codex_router_host::provider_operation_settlement::provider_session_record` | fn | Other extern | Controller, Mixed |
| `codex_router_host::provider_operation_settlement::provider_setting_name` | fn | Other extern | — |

#### `provider_session_command_port.rs`

| Emitted item | Kind | Recorded uses classes | Recorded using classes |
| --- | --- | --- | --- |
| `codex_router_host::provider_session_command_port::HostSessionCommandPort` | struct | ACP, Mixed, Other extern | Host, Mixed |
| `codex_router_host::provider_session_command_port::HostSessionCommandPort::cancel` | fn | Mixed, Other extern | — |
| `codex_router_host::provider_session_command_port::HostSessionCommandPort::close` | fn | Mixed, Other extern | — |
| `codex_router_host::provider_session_command_port::HostSessionCommandPort::compact` | fn | Mixed, Other extern | — |
| `codex_router_host::provider_session_command_port::HostSessionCommandPort::create` | fn | Mixed, Other extern | — |
| `codex_router_host::provider_session_command_port::HostSessionCommandPort::load_session` | fn | Mixed, Other extern | — |
| `codex_router_host::provider_session_command_port::HostSessionCommandPort::new` | fn | ACP, Mixed, Other extern | — |
| `codex_router_host::provider_session_command_port::HostSessionCommandPort::prompt` | fn | Mixed, Other extern | — |
| `codex_router_host::provider_session_command_port::HostSessionCommandPort::queue_add` | fn | Mixed, Other extern | — |
| `codex_router_host::provider_session_command_port::HostSessionCommandPort::queue_cancel` | fn | Mixed, Other extern | — |
| `codex_router_host::provider_session_command_port::HostSessionCommandPort::queue_list` | fn | Mixed, Other extern | — |
| `codex_router_host::provider_session_command_port::HostSessionCommandPort::queue_outcome` | fn | Mixed, Other extern | — |
| `codex_router_host::provider_session_command_port::HostSessionCommandPort::read_restore_baseline` | async fn | Mixed, Other extern | — |
| `codex_router_host::provider_session_command_port::HostSessionCommandPort::resume_session` | fn | Mixed, Other extern | — |
| `codex_router_host::provider_session_command_port::HostSessionCommandPort::sample_steer_target` | fn | Mixed, Other extern | — |
| `codex_router_host::provider_session_command_port::HostSessionCommandPort::set_setting` | fn | Mixed, Other extern | — |
| `codex_router_host::provider_session_command_port::HostSessionCommandPort::steer` | fn | Mixed, Other extern | — |
| `codex_router_host::provider_session_command_port::HostSessionCommandPort::stored_session` | async fn | Mixed, Other extern | — |
| `codex_router_host::provider_session_command_port::HostSessionCommandPort::wait_for_activation` | async fn | Mixed, Other extern | — |
| `codex_router_host::provider_session_command_port::HostSessionCommandPort::wait_for_restore_settlement` | async fn | Mixed, Other extern | — |
| `codex_router_host::provider_session_command_port::active_turn_id` | fn | Other extern | — |
| `codex_router_host::provider_session_command_port::board_session` | fn | Other extern | — |
| `codex_router_host::provider_session_command_port::default_policy` | fn | Other extern | — |
| `codex_router_host::provider_session_command_port::map_admission_failure` | fn | ACP, Other extern | — |
| `codex_router_host::provider_session_command_port::map_operation_failure` | fn | Other extern | — |
| `codex_router_host::provider_session_command_port::map_prompt_failure` | fn | ACP, Other extern | — |
| `codex_router_host::provider_session_command_port::map_runtime_failure` | fn | Other extern, acp_client_runtime | — |
| `codex_router_host::provider_session_command_port::map_steer_failure` | fn | ACP, Other extern | — |
| `codex_router_host::provider_session_command_port::pre_admission_store_elapsed` | fn | Other extern | — |
| `codex_router_host::provider_session_command_port::protocol_endpoint` | fn | Other extern | — |
| `codex_router_host::provider_session_command_port::protocol_session` | fn | Other extern | — |
| `codex_router_host::provider_session_command_port::provider_actor` | fn | Other extern | — |
| `codex_router_host::provider_session_command_port::queued_input` | fn | Controller, Other extern | — |
| `codex_router_host::provider_session_command_port::queued_input_outcome` | async fn | Controller, Other extern | — |
| `codex_router_host::provider_session_command_port::steer_target_failure` | fn | Other extern | — |
| `codex_router_host::provider_session_command_port::wait_for_queued_turn_start` | async fn | Other extern | — |
| `codex_router_host::provider_session_command_port::wait_for_session_event` | async fn | Other extern | — |
| `codex_router_host::provider_session_command_port::wait_for_settlement` | async fn | Mixed, Other extern | — |
| `codex_router_host::provider_session_command_port::wait_for_turn_start` | async fn | Other extern | — |
| `codex_router_host::provider_session_command_port::working_directory` | fn | Other extern | — |

#### `provider_session_command_port_literal_steer_test.rs`

No emitted item with a mapped declaration file in this graph.

#### `provider_session_command_port_prompt_admission_test.rs`

No emitted item with a mapped declaration file in this graph.

#### `provider_session_command_port_prompt_tool_test.rs`

No emitted item with a mapped declaration file in this graph.

#### `provider_session_command_port_steer_admission_test.rs`

No emitted item with a mapped declaration file in this graph.

#### `provider_session_command_port_turn_follow_up_test.rs`

No emitted item with a mapped declaration file in this graph.

#### `provider_session_command_port_wait_recheck_test.rs`

No emitted item with a mapped declaration file in this graph.

#### `provider_session_setup.rs`

| Emitted item | Kind | Recorded uses classes | Recorded using classes |
| --- | --- | --- | --- |
| `codex_router_host::provider_session_setup::BindingSessionSetup` | struct | Claude on ACP, Mixed, Other extern | Mixed |
| `codex_router_host::provider_session_setup::BindingSessionSetup::record_created_mode` | fn | Mixed, Other extern | — |
| `codex_router_host::provider_session_setup::BindingSessionSetup::record_requested_mode` | fn | Mixed | — |
| `codex_router_host::provider_session_setup::BindingSessionSetup::requested_mode` | fn | Mixed | — |
| `codex_router_host::provider_session_setup::BindingSessionSetup::set_work_roots` | fn | Claude on ACP, Mixed | — |
| `codex_router_host::provider_session_setup::BindingSessionSetup::work_roots` | fn | Claude on ACP, Mixed | — |
| `codex_router_host::provider_session_setup::RequestedModeRecord` | struct | Other extern | Mixed |
| `codex_router_host::provider_session_setup::RequestedModeRecord::from_report` | fn | Mixed, Other extern | — |
| `codex_router_host::provider_session_setup::restore_setup` | fn | Claude on ACP, Other extern | — |
| `codex_router_host::provider_session_setup::session_work_roots` | fn | Claude on ACP, Other extern | — |

#### `provider_session_setup_test.rs`

No emitted item with a mapped declaration file in this graph.

#### `session_owner_door.rs`

| Emitted item | Kind | Recorded uses classes | Recorded using classes |
| --- | --- | --- | --- |
| `codex_router_host::session_owner_door::OwnerDeliveryHandle` | struct | Controller, Other extern | Mixed |
| `codex_router_host::session_owner_door::OwnerDoorError` | enum | Other extern, acp_client_runtime | Mixed, Unknown Host file |
| `codex_router_host::session_owner_door::SessionCatalogueReply` | struct | Other extern | Mixed |
| `codex_router_host::session_owner_door::SessionCatalogueReply::send` | fn | Mixed, Other extern | — |
| `codex_router_host::session_owner_door::SessionOwnerAddress` | struct | Controller, Mixed, Other extern, Unknown Host file | Controller, Mixed |
| `codex_router_host::session_owner_door::SessionOwnerAddress::admit` | async fn | Mixed, Other extern | — |
| `codex_router_host::session_owner_door::SessionOwnerAddress::cancel` | async fn | Controller, Mixed, Other extern | — |
| `codex_router_host::session_owner_door::SessionOwnerAddress::cancel_operation` | async fn | Mixed, Other extern | — |
| `codex_router_host::session_owner_door::SessionOwnerAddress::cancel_queued` | async fn | Mixed, Other extern | — |
| `codex_router_host::session_owner_door::SessionOwnerAddress::cancel_turn` | async fn | Mixed, Other extern | — |
| `codex_router_host::session_owner_door::SessionOwnerAddress::catalog` | async fn | Mixed, Other extern | — |
| `codex_router_host::session_owner_door::SessionOwnerAddress::defer_queued_admission` | fn | Controller, Mixed, Other extern | — |
| `codex_router_host::session_owner_door::SessionOwnerAddress::expect_confirmed_mode` | fn | Mixed, Other extern | — |
| `codex_router_host::session_owner_door::SessionOwnerAddress::join_restore` | async fn | Mixed, Other extern | — |
| `codex_router_host::session_owner_door::SessionOwnerAddress::release_queued_admission` | fn | Mixed, Other extern | — |
| `codex_router_host::session_owner_door::SessionOwnerAddress::remember_approval` | fn | Controller, Mixed, Other extern | — |
| `codex_router_host::session_owner_door::SessionOwnerAddress::remember_notice` | fn | Controller, Mixed, Other extern | — |
| `codex_router_host::session_owner_door::SessionOwnerAddress::report_event` | fn | Mixed, Other extern, acp_client_runtime | — |
| `codex_router_host::session_owner_door::SessionOwnerAddress::restore` | async fn | Controller, Mixed, Other extern | — |
| `codex_router_host::session_owner_door::SessionOwnerAddress::restore_explicit` | async fn | Controller, Mixed, Other extern | — |
| `codex_router_host::session_owner_door::SessionOwnerAddress::restore_for_delivery` | async fn | Controller, Mixed, Other extern | — |
| `codex_router_host::session_owner_door::SessionOwnerAddress::settle` | async fn | Controller, Mixed, Other extern | — |
| `codex_router_host::session_owner_door::SessionOwnerAddress::snapshots` | fn | Mixed, Other extern | — |
| `codex_router_host::session_owner_door::SessionOwnerAddress::start_delivery` | async fn | Mixed, Other extern | — |
| `codex_router_host::session_owner_door::SessionOwnerAddress::start_delivery_with_evidence` | async fn | Controller, Mixed, Other extern | — |
| `codex_router_host::session_owner_door::SessionOwnerAddress::submit_input` | async fn | Controller, Mixed, Other extern | — |
| `codex_router_host::session_owner_door::SessionOwnerDoor` | struct | Controller, Mixed, Other extern, Unknown Host file | Controller, Mixed |
| `codex_router_host::session_owner_door::SessionOwnerDoor::bind` | fn | Controller, Mixed, Other extern | — |
| `codex_router_host::session_owner_door::SessionOwnerDoor::cancel_waiting_inputs` | async fn | Mixed, Other extern | — |
| `codex_router_host::session_owner_door::SessionOwnerDoor::existing` | fn | Mixed, Other extern | — |
| `codex_router_host::session_owner_door::SessionOwnerDoor::existing_provider_session` | fn | Mixed, Other extern | — |
| `codex_router_host::session_owner_door::SessionOwnerDoor::install_binding_permit` | fn | Host, Mixed, Other extern | — |
| `codex_router_host::session_owner_door::SessionOwnerDoor::install_snapshot_observer` | fn | Mixed, Other extern | — |
| `codex_router_host::session_owner_door::SessionOwnerDoor::new` | fn | Controller, Mixed, Other extern, Unknown Host file | — |
| `codex_router_host::session_owner_door::SessionOwnerDoor::open` | fn | Claude on ACP, Mixed, Other extern | — |
| `codex_router_host::session_owner_door::SessionOwnerDoor::prepare_adopted` | fn | Claude on ACP, Controller, Mixed, Other extern | — |
| `codex_router_host::session_owner_door::SessionOwnerDoor::prepare_adopted_with_binding` | fn | Claude on ACP, Controller, Mixed, Other extern | — |
| `codex_router_host::session_owner_door::SessionOwnerDoor::shutdown` | async fn | Mixed, Other extern | — |
| `codex_router_host::session_owner_door::SessionOwnerSnapshotObserver` | trait | — | Mixed |
| `codex_router_host::session_owner_door::prompt_with_requirements` | fn | Other extern | — |

#### `session_owner_door_test.rs`

No emitted item with a mapped declaration file in this graph.

#### `session_owner_publication.rs`

| Emitted item | Kind | Recorded uses classes | Recorded using classes |
| --- | --- | --- | --- |
| `codex_router_host::session_owner_publication::SessionOwnerPublisher` | struct | Other extern | Controller, Mixed |
| `codex_router_host::session_owner_publication::SessionOwnerPublisher::new` | fn | Mixed, Other extern | — |
| `codex_router_host::session_owner_publication::SessionOwnerPublisher::publish` | fn | Mixed, Other extern, acp_client_runtime | — |
| `codex_router_host::session_owner_publication::adapt_batch` | fn | Other extern | — |
| `codex_router_host::session_owner_publication::adapt_fact` | fn | Other extern | — |
| `codex_router_host::session_owner_publication::stamp` | fn | Other extern | — |

#### `session_owner_registry.rs`

| Emitted item | Kind | Recorded uses classes | Recorded using classes |
| --- | --- | --- | --- |
| `codex_router_host::session_owner_registry::FailedOwnerInput` | enum | Controller | Mixed |
| `codex_router_host::session_owner_registry::FailedOwnerSettlement` | struct | Controller, Mixed, Other extern | Controller, Mixed |
| `codex_router_host::session_owner_registry::OwnerEntry` | struct | Mixed, Other extern | Mixed |
| `codex_router_host::session_owner_registry::OwnerEntry::from` | fn | Mixed | — |
| `codex_router_host::session_owner_registry::OwnerTaskLaunch` | struct | Mixed, Other extern, acp_client_runtime | Mixed |
| `codex_router_host::session_owner_registry::RegisteredOwner` | struct | Other extern, acp_client_runtime | Mixed |
| `codex_router_host::session_owner_registry::RegisteredSession` | struct | Controller, Mixed | Mixed |
| `codex_router_host::session_owner_registry::RegistryEntries` | struct | Mixed, Other extern | Mixed |
| `codex_router_host::session_owner_registry::SessionEntry` | struct | Controller, Mixed | Mixed |
| `codex_router_host::session_owner_registry::SessionEntry::registered` | fn | Mixed | — |
| `codex_router_host::session_owner_registry::SessionOwnerRegistry` | struct | Host, Mixed, Other extern | Mixed |
| `codex_router_host::session_owner_registry::SessionOwnerRegistry::adopt` | fn | Controller, Mixed, Other extern | — |
| `codex_router_host::session_owner_registry::SessionOwnerRegistry::begin_create` | fn | Mixed, Other extern | — |
| `codex_router_host::session_owner_registry::SessionOwnerRegistry::entries` | fn | Mixed, Other extern | — |
| `codex_router_host::session_owner_registry::SessionOwnerRegistry::get_or_insert` | fn | Mixed, Other extern | — |
| `codex_router_host::session_owner_registry::SessionOwnerRegistry::install_binding_permit` | fn | Host, Mixed, Other extern | — |
| `codex_router_host::session_owner_registry::SessionOwnerRegistry::launch` | fn | Mixed, Other extern | — |
| `codex_router_host::session_owner_registry::SessionOwnerRegistry::new` | fn | Mixed, Other extern | — |
| `codex_router_host::session_owner_registry::SessionOwnerRegistry::new_lane` | fn | Controller, Mixed, Other extern | — |
| `codex_router_host::session_owner_registry::SessionOwnerRegistry::replace_failed_with` | fn | Mixed, Other extern | — |
| `codex_router_host::session_owner_registry::SessionOwnerRegistry::retire_create` | fn | Mixed, Other extern | — |
| `codex_router_host::session_owner_registry::SessionOwnerRegistry::session` | fn | Mixed, Other extern | — |
| `codex_router_host::session_owner_registry::SessionOwnerRegistryError` | enum | Controller | Mixed, Unknown Host file |
| `codex_router_host::session_owner_registry::SessionRegistration` | struct | Controller, Mixed, Other extern | Mixed |
| `codex_router_host::session_owner_registry::owner_proved_unsent` | fn | Other extern | Controller |

#### `session_owner_registry_test.rs`

No emitted item with a mapped declaration file in this graph.

#### `session_owner_work_refusal_test.rs`

No emitted item with a mapped declaration file in this graph.

### 4. File pairs with uses in both directions

Pairs are physical files recoverable in both directions from emitted edges. A compiler-resolved body-call cycle cannot be ruled in or out from this graph.

| Controller file | Other file | Other class |
| --- | --- | --- |
| `external_provider_supervisor/provider_operation_finish.rs` | `external_provider_supervisor.rs` | Mixed |
| `session_owner_door_creation.rs` | `session_owner_door.rs` | Mixed |
| `session_store_lane.rs` | `session_store_dispatch.rs` | Host |

### 5. Counts

| File class | Files |
| --- | --- |
| Controller | 66 |
| Mixed | 46 |
| ACP | 48 |
| Claude on ACP | 4 |
| Host | 117 |

| Table 1 target class | Distinct attributable non-module items |
| --- | --- |
| Host | 19 |
| ACP | 0 |
| Claude on ACP | 1 |
| acp_client_runtime | 10 |
| acp_provider_adapters | 0 |
| agent_client_protocol | 0 |
| Total | 30 |

| Table 2 using class | Distinct attributable non-module items |
| --- | --- |
| Host | 20 |
| ACP | 15 |
| Claude on ACP | 0 |
| Union across classes | 29 |

A Table 2 item used by several classes contributes once to each applicable class and once to the union.

| Other observation | Count |
| --- | --- |
| Table 1 mapped module-level rows | 0 |
| Table 2 mapped module-level rows | 2 |
| Annotated mixed files | 46 |
| Emitted non-module items with a mapped mixed declaration file | 266 |
| Mixed would-move and remaining item totals | Unavailable |
| Observed physical file pairs in Table 4 | 3 |
| Possibly crossing uses with unresolved physical endpoint below | 191 |
| All internal graph node IDs with unresolved physical file | 596 |
| Active Host modules with mapped file or inline declaration | 129 |
| Other emitted Host modules with unresolved physical file | 0 |
| Mapped Host modules with only module-level evidence | 1 |

No exact ACP-provider-adapters or agent-client-protocol target IDs in the table means the graph emitted none satisfying the recorded edge rule. It does not measure calls or source-level imports omitted by the walker.

### Module-level and location gaps

Modules below have no emitted item with a separately attributable declaration within that module. The edges shown are the module node’s own recorded uses and using nodes.

| Emitted module | File | Module uses | Uses of module |
| --- | --- | --- | --- |
| `codex_router_host::operation_machines` | `operation_machines/mod.rs` | — | — |

The following uses may cross the cut. Each unresolved endpoint is left at its canonical graph ID and nearest module. It is excluded from the physical-file rows and counts.

| Direction | Using graph node | Used graph node | Using location | Used location |
| --- | --- | --- | --- | --- |
| In, target class unresolved | `codex_router_host` | `codex_router_host::external_provider_runtime::acp_scripted_fixture::AcpFixtureScript` | `lib.rs` | `codex_router_host::external_provider_runtime` · DOT names the canonical owner; explicit declaration file unavailable |
| In, target class unresolved | `codex_router_host` | `codex_router_host::external_provider_runtime::acp_scripted_fixture::launch_fixture_agent` | `lib.rs` | `codex_router_host::external_provider_runtime` · DOT names the canonical owner; explicit declaration file unavailable |
| In, target class unresolved | `codex_router_host` | `codex_router_host::session_owner_preparation_fixture::DeliveryAckControl` | `lib.rs` | `codex_router_host` · DOT names the canonical owner; explicit declaration file unavailable |
| In, target class unresolved | `codex_router_host` | `codex_router_host::session_owner_preparation_fixture::DeliveryAcknowledgement` | `lib.rs` | `codex_router_host` · DOT names the canonical owner; explicit declaration file unavailable |
| Out, source class unresolved | `codex_router_host::app_server_endpoint_guard::AppServerEndpointError::fmt` | `codex_router_host::app_server_endpoint_guard::AppServerEndpointError` | `codex_router_host::app_server_endpoint_guard` · no unique declaration file emitted or mapped | `app_server_endpoint_guard.rs` |
| Out, source class unresolved | `codex_router_host::app_server_endpoint_guard::AppServerEndpointError::source` | `codex_router_host::app_server_endpoint_guard::AppServerEndpointError` | `codex_router_host::app_server_endpoint_guard` · DOT names the canonical owner; explicit declaration file unavailable | `app_server_endpoint_guard.rs` |
| Out, source class unresolved | `codex_router_host::app_server_shutdown::AppServerShutdownError::fmt` | `codex_router_host::app_server_shutdown::AppServerShutdownError` | `codex_router_host::app_server_shutdown` · no unique declaration file emitted or mapped | `app_server_shutdown.rs` |
| Out, source class unresolved | `codex_router_host::app_server_shutdown::AppServerShutdownError::from` | `codex_router_host::app_server_shutdown::AppServerShutdownError` | `codex_router_host::app_server_shutdown` · DOT names the canonical owner; explicit declaration file unavailable | `app_server_shutdown.rs` |
| Out, source class unresolved | `codex_router_host::app_server_shutdown::AppServerShutdownError::from` | `codex_router_host::process_group_child::ProcessGroupError` | `codex_router_host::app_server_shutdown` · DOT names the canonical owner; explicit declaration file unavailable | `process_group_child.rs` |
| Out, source class unresolved | `codex_router_host::app_server_shutdown::AppServerShutdownError::source` | `codex_router_host::app_server_shutdown::AppServerShutdownError` | `codex_router_host::app_server_shutdown` · DOT names the canonical owner; explicit declaration file unavailable | `app_server_shutdown.rs` |
| Out, source class unresolved | `codex_router_host::auth_file_reload::AuthFile::deserialize` | `codex_router_host::auth_file_reload::AuthFile` | `codex_router_host::auth_file_reload` · DOT names the canonical owner; explicit declaration file unavailable | `auth_file_reload.rs` |
| Out, source class unresolved | `codex_router_host::auth_file_reload::AuthTokens::deserialize` | `codex_router_host::auth_file_reload::AuthTokens` | `codex_router_host::auth_file_reload` · DOT names the canonical owner; explicit declaration file unavailable | `auth_file_reload.rs` |
| Out, source class unresolved | `codex_router_host::auth_file_reload::native_auth_reload::AccountRead::deserialize` | `codex_router_host::auth_file_reload::native_auth_reload::AccountRead` | `codex_router_host::auth_file_reload::native_auth_reload` · DOT names the canonical owner; explicit declaration file unavailable | `auth_file_reload/native_auth_reload.rs` |
| Out, source class unresolved | `codex_router_host::auth_file_reload::native_auth_reload::CachedAuthStatus::deserialize` | `codex_router_host::auth_file_reload::native_auth_reload::CachedAuthStatus` | `codex_router_host::auth_file_reload::native_auth_reload` · DOT names the canonical owner; explicit declaration file unavailable | `auth_file_reload/native_auth_reload.rs` |
| Out, source class unresolved | `codex_router_host::auth_file_reload::native_auth_reload::NativeAccount::deserialize` | `codex_router_host::auth_file_reload::native_auth_reload::NativeAccount` | `codex_router_host::auth_file_reload::native_auth_reload` · DOT names the canonical owner; explicit declaration file unavailable | `auth_file_reload/native_auth_reload.rs` |
| Out, source class unresolved | `codex_router_host::auth_file_reload::native_auth_reload::WorkspaceRouting::deserialize` | `codex_router_host::auth_file_reload::native_auth_reload::WorkspaceRouting` | `codex_router_host::auth_file_reload::native_auth_reload` · DOT names the canonical owner; explicit declaration file unavailable | `auth_file_reload/native_auth_reload.rs` |
| In, target class unresolved | `codex_router_host::binding_dispatch_permit::BindingUncertainty` | `codex_router_host::binding_store_fixture::BindingStoreFixture` | `binding_dispatch_permit.rs` | `codex_router_host` · DOT names the canonical owner; explicit declaration file unavailable |
| Out, source class unresolved | `codex_router_host::claude_code_peer_delivery_route::PeerLookupFailure::fmt` | `codex_router_host::claude_code_peer_delivery_route::PeerLookupFailure` | `codex_router_host::claude_code_peer_delivery_route` · no unique declaration file emitted or mapped | `claude_code_peer_delivery_route.rs` |
| Out, source class unresolved | `codex_router_host::claude_code_peer_delivery_route::PeerLookupFailure::from` | `codex_router_host::claude_code_peer_delivery_route::PeerLookupFailure` | `codex_router_host::claude_code_peer_delivery_route` · DOT names the canonical owner; explicit declaration file unavailable | `claude_code_peer_delivery_route.rs` |
| Out, source class unresolved | `codex_router_host::claude_code_peer_delivery_route::PeerLookupFailure::source` | `codex_router_host::claude_code_peer_delivery_route::PeerLookupFailure` | `codex_router_host::claude_code_peer_delivery_route` · DOT names the canonical owner; explicit declaration file unavailable | `claude_code_peer_delivery_route.rs` |
| Out, source class unresolved | `codex_router_host::codex_update_preparation::UpdateDeadlineError::fmt` | `codex_router_host::codex_update_preparation::UpdateDeadlineError` | `codex_router_host::codex_update_preparation` · no unique declaration file emitted or mapped | `codex_update_preparation.rs` |
| Out, source class unresolved | `codex_router_host::collaboration_runtime::CollaborationFailure::fmt` | `codex_router_host::collaboration_runtime::CollaborationFailure` | `codex_router_host::collaboration_runtime` · no unique declaration file emitted or mapped | `collaboration_runtime.rs` |
| Out, source class unresolved | `codex_router_host::collaboration_runtime::CollaborationFailure::source` | `codex_router_host::collaboration_runtime::CollaborationFailure` | `codex_router_host::collaboration_runtime` · DOT names the canonical owner; explicit declaration file unavailable | `collaboration_runtime.rs` |
| Out, source class unresolved | `codex_router_host::collaboration_runtime::provider_retention::ProviderRetentionError::fmt` | `codex_router_host::collaboration_runtime::provider_retention::ProviderRetentionError` | `codex_router_host::collaboration_runtime::provider_retention` · no unique declaration file emitted or mapped | `collaboration_runtime/provider_retention.rs` |
| Out, source class unresolved | `codex_router_host::collaboration_runtime::provider_retention::ProviderRetentionError::from` | `codex_router_host::collaboration_runtime::provider_retention::ProviderRetentionError` | `codex_router_host::collaboration_runtime::provider_retention` · DOT names the canonical owner; explicit declaration file unavailable | `collaboration_runtime/provider_retention.rs` |
| Out, source class unresolved | `codex_router_host::collaboration_runtime::provider_retention::ProviderRetentionError::source` | `codex_router_host::collaboration_runtime::provider_retention::ProviderRetentionError` | `codex_router_host::collaboration_runtime::provider_retention` · DOT names the canonical owner; explicit declaration file unavailable | `collaboration_runtime/provider_retention.rs` |
| Out, source class unresolved | `codex_router_host::collaboration_runtime::provider_retention::ProviderRetentionPass::Error` | `codex_router_host::collaboration_runtime::provider_retention::ProviderRetentionError` | `codex_router_host::collaboration_runtime::provider_retention` · DOT names the canonical owner; explicit declaration file unavailable | `collaboration_runtime/provider_retention.rs` |
| In, target class unresolved | `codex_router_host::external_provider_runtime::ExternalProviderRuntime` | `codex_router_host::session_owner_preparation_fixture::DeliveryAckControl` | `external_provider_runtime.rs` | `codex_router_host` · DOT names the canonical owner; explicit declaration file unavailable |
| In, target class unresolved | `codex_router_host::external_provider_runtime::ExternalProviderRuntime` | `codex_router_host::session_owner_preparation_fixture::PreparationFixture` | `external_provider_runtime.rs` | `codex_router_host` · DOT names the canonical owner; explicit declaration file unavailable |
| Out, source class unresolved | `codex_router_host::external_provider_runtime::acp_scripted_fixture::AcpFixtureScript::launch` | `acp_client_runtime::provider_client_contract::ExternalProviderLaunch` | `codex_router_host::external_provider_runtime` · DOT names the canonical owner; explicit declaration file unavailable | acp_client_runtime |
| Out, source class unresolved | `codex_router_host::external_provider_runtime::acp_scripted_fixture::launch_fixture_agent` | `acp_client_runtime::provider_client_contract::ExternalProviderLaunch` | `codex_router_host::external_provider_runtime` · DOT names the canonical owner; explicit declaration file unavailable | acp_client_runtime |
| In | `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::held_result_for_test` | `codex_router_host::external_provider_supervisor::provider_operation_index` | `codex_router_host::external_provider_supervisor` · DOT names the canonical owner; explicit declaration file unavailable | `external_provider_supervisor/provider_operation_index.rs` |
| Out, source class unresolved | `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::open_provider_fixture` | `acp_client_runtime::provider_client_contract::ExternalProviderRuntimeError` | `codex_router_host::external_provider_supervisor` · DOT names the canonical owner; explicit declaration file unavailable | acp_client_runtime |
| Out, source class unresolved | `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::wait_for_session_retirement_fixture` | `acp_client_runtime::provider_client_contract::ExternalProviderRuntimeError` | `codex_router_host::external_provider_supervisor` · DOT names the canonical owner; explicit declaration file unavailable | acp_client_runtime |
| In | `codex_router_host::external_provider_supervisor::ExternalProviderSupervisor::with_fixture_hub` | `codex_router_host::external_provider_supervisor::harness_connection::ExternalProviderBinding` | `codex_router_host::external_provider_supervisor` · DOT names the canonical owner; explicit declaration file unavailable | `external_provider_supervisor/harness_connection.rs` |
| Out | `codex_router_host::external_provider_supervisor::harness_connection` | `codex_router_host::session_owner_preparation_fixture::PreparationFixture` | `external_provider_supervisor/harness_connection.rs` | `codex_router_host` · DOT names the canonical owner; explicit declaration file unavailable |
| In | `codex_router_host::external_provider_supervisor::provider_operation_index::HeldResult::try_hold` | `codex_router_host::external_provider_supervisor::provider_operation_index` | `codex_router_host::external_provider_supervisor::provider_operation_index` · impl declaration unresolved; candidate files: crates/codex-router-host/src/external_provider_supervisor/provider_operation_index.rs | `external_provider_supervisor/provider_operation_index.rs` |
| Out, source class unresolved | `codex_router_host::host_configuration::HostDeadlineError::fmt` | `codex_router_host::host_configuration::HostDeadlineError` | `codex_router_host::host_configuration` · no unique declaration file emitted or mapped | `host_configuration.rs` |
| Out, source class unresolved | `codex_router_host::host_port_selection::HostPortSelection::deserialize` | `codex_router_host::host_port_selection::HostPortSelection` | `codex_router_host::host_port_selection` · DOT names the canonical owner; explicit declaration file unavailable | `host_port_selection.rs` |
| Out, source class unresolved | `codex_router_host::host_port_selection::HostPortSelection::serialize` | `codex_router_host::host_port_selection::HostPortSelection` | `codex_router_host::host_port_selection` · DOT names the canonical owner; explicit declaration file unavailable | `host_port_selection.rs` |
| Out, source class unresolved | `codex_router_host::host_port_selection::HostPortSource::deserialize` | `codex_router_host::host_port_selection::HostPortSource` | `codex_router_host::host_port_selection` · DOT names the canonical owner; explicit declaration file unavailable | `host_port_selection.rs` |
| Out, source class unresolved | `codex_router_host::host_port_selection::HostPortSource::serialize` | `codex_router_host::host_port_selection::HostPortSource` | `codex_router_host::host_port_selection` · DOT names the canonical owner; explicit declaration file unavailable | `host_port_selection.rs` |
| Out, source class unresolved | `codex_router_host::host_port_selection::SelectedHostPort::deserialize` | `codex_router_host::host_port_selection::SelectedHostPort` | `codex_router_host::host_port_selection` · DOT names the canonical owner; explicit declaration file unavailable | `host_port_selection.rs` |
| Out, source class unresolved | `codex_router_host::host_port_selection::SelectedHostPort::serialize` | `codex_router_host::host_port_selection::SelectedHostPort` | `codex_router_host::host_port_selection` · DOT names the canonical owner; explicit declaration file unavailable | `host_port_selection.rs` |
| Out, source class unresolved | `codex_router_host::host_restart_preflight::RestartPortPreflightError::fmt` | `codex_router_host::host_restart_preflight::RestartPortPreflightError` | `codex_router_host::host_restart_preflight` · no unique declaration file emitted or mapped | `host_restart_preflight.rs` |
| Out, source class unresolved | `codex_router_host::host_restart_preflight::RestartPortPreflightError::from` | `codex_router_host::host_restart_preflight::RestartPortPreflightError` | `codex_router_host::host_restart_preflight` · DOT names the canonical owner; explicit declaration file unavailable | `host_restart_preflight.rs` |
| Out, source class unresolved | `codex_router_host::host_restart_preflight::RestartPortPreflightError::from` | `codex_router_host::port_configuration::PortConfigurationError` | `codex_router_host::host_restart_preflight` · DOT names the canonical owner; explicit declaration file unavailable | `port_configuration.rs` |
| Out, source class unresolved | `codex_router_host::host_restart_preflight::RestartPortPreflightError::source` | `codex_router_host::host_restart_preflight::RestartPortPreflightError` | `codex_router_host::host_restart_preflight` · DOT names the canonical owner; explicit declaration file unavailable | `host_restart_preflight.rs` |
| Out, source class unresolved | `codex_router_host::host_singleton_authority::InstanceAcquireError::fmt` | `codex_router_host::host_singleton_authority::InstanceAcquireError` | `codex_router_host::host_singleton_authority` · no unique declaration file emitted or mapped | `host_singleton_authority.rs` |
| Out, source class unresolved | `codex_router_host::host_singleton_authority::InstanceAcquireError::source` | `codex_router_host::host_singleton_authority::InstanceAcquireError` | `codex_router_host::host_singleton_authority` · DOT names the canonical owner; explicit declaration file unavailable | `host_singleton_authority.rs` |
| Out, source class unresolved | `codex_router_host::lifecycle_owner::HostError::fmt` | `codex_router_host::lifecycle_owner::HostError` | `codex_router_host::lifecycle_owner` · no unique declaration file emitted or mapped | `lifecycle_owner.rs` |
| Out, source class unresolved | `codex_router_host::lifecycle_owner::HostError::from` | `codex_router_host::app_server_endpoint_guard::AppServerEndpointError` | `codex_router_host::lifecycle_owner` · DOT names the canonical owner; explicit declaration file unavailable | `app_server_endpoint_guard.rs` |
| Out, source class unresolved | `codex_router_host::lifecycle_owner::HostError::from` | `codex_router_host::app_server_shutdown::AppServerShutdownError` | `codex_router_host::lifecycle_owner` · DOT names the canonical owner; explicit declaration file unavailable | `app_server_shutdown.rs` |
| Out, source class unresolved | `codex_router_host::lifecycle_owner::HostError::from` | `codex_router_host::host_singleton_authority::InstanceAcquireError` | `codex_router_host::lifecycle_owner` · DOT names the canonical owner; explicit declaration file unavailable | `host_singleton_authority.rs` |
| Out, source class unresolved | `codex_router_host::lifecycle_owner::HostError::from` | `codex_router_host::lifecycle_owner::HostError` | `codex_router_host::lifecycle_owner` · DOT names the canonical owner; explicit declaration file unavailable | `lifecycle_owner.rs` |
| Out, source class unresolved | `codex_router_host::lifecycle_owner::HostError::from` | `codex_router_host::managed_app_server::AppServerReadinessError` | `codex_router_host::lifecycle_owner` · DOT names the canonical owner; explicit declaration file unavailable | `managed_app_server.rs` |
| Out, source class unresolved | `codex_router_host::lifecycle_owner::HostError::from` | `codex_router_host::owned_router::RouterShutdownError` | `codex_router_host::lifecycle_owner` · DOT names the canonical owner; explicit declaration file unavailable | `owned_router.rs` |
| Out, source class unresolved | `codex_router_host::lifecycle_owner::HostError::from` | `codex_router_host::process_group_child::ProcessGroupError` | `codex_router_host::lifecycle_owner` · DOT names the canonical owner; explicit declaration file unavailable | `process_group_child.rs` |
| Out, source class unresolved | `codex_router_host::lifecycle_owner::HostError::from` | `codex_router_host::router_compatibility::RouterProbeError` | `codex_router_host::lifecycle_owner` · DOT names the canonical owner; explicit declaration file unavailable | `router_compatibility.rs` |
| Out, source class unresolved | `codex_router_host::lifecycle_owner::HostError::source` | `codex_router_host::lifecycle_owner::HostError` | `codex_router_host::lifecycle_owner` · DOT names the canonical owner; explicit declaration file unavailable | `lifecycle_owner.rs` |
| Out, source class unresolved | `codex_router_host::lifecycle_state::AppServerCondition::deserialize` | `codex_router_host::lifecycle_state::AppServerCondition` | `codex_router_host::lifecycle_state` · DOT names the canonical owner; explicit declaration file unavailable | `lifecycle_state.rs` |
| Out, source class unresolved | `codex_router_host::lifecycle_state::AppServerCondition::serialize` | `codex_router_host::lifecycle_state::AppServerCondition` | `codex_router_host::lifecycle_state` · DOT names the canonical owner; explicit declaration file unavailable | `lifecycle_state.rs` |
| Out, source class unresolved | `codex_router_host::lifecycle_state::ExecutableRelation::deserialize` | `codex_router_host::lifecycle_state::ExecutableRelation` | `codex_router_host::lifecycle_state` · DOT names the canonical owner; explicit declaration file unavailable | `lifecycle_state.rs` |
| Out, source class unresolved | `codex_router_host::lifecycle_state::ExecutableRelation::serialize` | `codex_router_host::lifecycle_state::ExecutableRelation` | `codex_router_host::lifecycle_state` · DOT names the canonical owner; explicit declaration file unavailable | `lifecycle_state.rs` |
| Out, source class unresolved | `codex_router_host::lifecycle_state::HostOperation::deserialize` | `codex_router_host::lifecycle_state::HostOperation` | `codex_router_host::lifecycle_state` · DOT names the canonical owner; explicit declaration file unavailable | `lifecycle_state.rs` |
| Out, source class unresolved | `codex_router_host::lifecycle_state::HostOperation::serialize` | `codex_router_host::lifecycle_state::HostOperation` | `codex_router_host::lifecycle_state` · DOT names the canonical owner; explicit declaration file unavailable | `lifecycle_state.rs` |
| Out, source class unresolved | `codex_router_host::lifecycle_state::HostPhase::deserialize` | `codex_router_host::lifecycle_state::HostPhase` | `codex_router_host::lifecycle_state` · DOT names the canonical owner; explicit declaration file unavailable | `lifecycle_state.rs` |
| Out, source class unresolved | `codex_router_host::lifecycle_state::HostPhase::serialize` | `codex_router_host::lifecycle_state::HostPhase` | `codex_router_host::lifecycle_state` · DOT names the canonical owner; explicit declaration file unavailable | `lifecycle_state.rs` |
| Out, source class unresolved | `codex_router_host::lifecycle_state::HostSnapshot::deserialize` | `codex_router_host::lifecycle_state::HostSnapshot` | `codex_router_host::lifecycle_state` · DOT names the canonical owner; explicit declaration file unavailable | `lifecycle_state.rs` |
| Out, source class unresolved | `codex_router_host::lifecycle_state::HostSnapshot::serialize` | `codex_router_host::lifecycle_state::HostSnapshot` | `codex_router_host::lifecycle_state` · DOT names the canonical owner; explicit declaration file unavailable | `lifecycle_state.rs` |
| Out, source class unresolved | `codex_router_host::lifecycle_state::HostedReadiness::deserialize` | `codex_router_host::lifecycle_state::HostedReadiness` | `codex_router_host::lifecycle_state` · DOT names the canonical owner; explicit declaration file unavailable | `lifecycle_state.rs` |
| Out, source class unresolved | `codex_router_host::lifecycle_state::HostedReadiness::serialize` | `codex_router_host::lifecycle_state::HostedReadiness` | `codex_router_host::lifecycle_state` · DOT names the canonical owner; explicit declaration file unavailable | `lifecycle_state.rs` |
| Out, source class unresolved | `codex_router_host::lifecycle_state::LifecycleOutcome::deserialize` | `codex_router_host::lifecycle_state::LifecycleOutcome` | `codex_router_host::lifecycle_state` · DOT names the canonical owner; explicit declaration file unavailable | `lifecycle_state.rs` |
| Out, source class unresolved | `codex_router_host::lifecycle_state::LifecycleOutcome::serialize` | `codex_router_host::lifecycle_state::LifecycleOutcome` | `codex_router_host::lifecycle_state` · DOT names the canonical owner; explicit declaration file unavailable | `lifecycle_state.rs` |
| Out, source class unresolved | `codex_router_host::lifecycle_state::LifecycleOutcomeClassification::deserialize` | `codex_router_host::lifecycle_state::LifecycleOutcomeClassification` | `codex_router_host::lifecycle_state` · DOT names the canonical owner; explicit declaration file unavailable | `lifecycle_state.rs` |
| Out, source class unresolved | `codex_router_host::lifecycle_state::LifecycleOutcomeClassification::serialize` | `codex_router_host::lifecycle_state::LifecycleOutcomeClassification` | `codex_router_host::lifecycle_state` · DOT names the canonical owner; explicit declaration file unavailable | `lifecycle_state.rs` |
| Out, source class unresolved | `codex_router_host::lifecycle_state::RecoveryBudget::deserialize` | `codex_router_host::lifecycle_state::RecoveryBudget` | `codex_router_host::lifecycle_state` · DOT names the canonical owner; explicit declaration file unavailable | `lifecycle_state.rs` |
| Out, source class unresolved | `codex_router_host::lifecycle_state::RecoveryBudget::serialize` | `codex_router_host::lifecycle_state::RecoveryBudget` | `codex_router_host::lifecycle_state` · DOT names the canonical owner; explicit declaration file unavailable | `lifecycle_state.rs` |
| Out, source class unresolved | `codex_router_host::lifecycle_state::RemoteControlCondition::deserialize` | `codex_router_host::lifecycle_state::RemoteControlCondition` | `codex_router_host::lifecycle_state` · DOT names the canonical owner; explicit declaration file unavailable | `lifecycle_state.rs` |
| Out, source class unresolved | `codex_router_host::lifecycle_state::RemoteControlCondition::serialize` | `codex_router_host::lifecycle_state::RemoteControlCondition` | `codex_router_host::lifecycle_state` · DOT names the canonical owner; explicit declaration file unavailable | `lifecycle_state.rs` |
| Out, source class unresolved | `codex_router_host::lifecycle_state::RemoteControlIdentity::deserialize` | `codex_router_host::lifecycle_state::RemoteControlIdentity` | `codex_router_host::lifecycle_state` · DOT names the canonical owner; explicit declaration file unavailable | `lifecycle_state.rs` |
| Out, source class unresolved | `codex_router_host::lifecycle_state::RemoteControlIdentity::serialize` | `codex_router_host::lifecycle_state::RemoteControlIdentity` | `codex_router_host::lifecycle_state` · DOT names the canonical owner; explicit declaration file unavailable | `lifecycle_state.rs` |
| Out, source class unresolved | `codex_router_host::lifecycle_state::RouterCondition::deserialize` | `codex_router_host::lifecycle_state::RouterCondition` | `codex_router_host::lifecycle_state` · DOT names the canonical owner; explicit declaration file unavailable | `lifecycle_state.rs` |
| Out, source class unresolved | `codex_router_host::lifecycle_state::RouterCondition::serialize` | `codex_router_host::lifecycle_state::RouterCondition` | `codex_router_host::lifecycle_state` · DOT names the canonical owner; explicit declaration file unavailable | `lifecycle_state.rs` |
| Out, source class unresolved | `codex_router_host::login_reload_outcome::LoginReloadOutcome::deserialize` | `codex_router_host::login_reload_outcome::LoginReloadOutcome` | `codex_router_host::login_reload_outcome` · DOT names the canonical owner; explicit declaration file unavailable | `login_reload_outcome.rs` |
| Out, source class unresolved | `codex_router_host::login_reload_outcome::LoginReloadOutcome::serialize` | `codex_router_host::login_reload_outcome::LoginReloadOutcome` | `codex_router_host::login_reload_outcome` · DOT names the canonical owner; explicit declaration file unavailable | `login_reload_outcome.rs` |
| Out, source class unresolved | `codex_router_host::managed_app_server::AppServerReadinessError::fmt` | `codex_router_host::managed_app_server::AppServerReadinessError` | `codex_router_host::managed_app_server` · no unique declaration file emitted or mapped | `managed_app_server.rs` |
| Out, source class unresolved | `codex_router_host::managed_app_server::AppServerReadinessError::from` | `codex_router_host::managed_app_server::AppServerReadinessError` | `codex_router_host::managed_app_server` · DOT names the canonical owner; explicit declaration file unavailable | `managed_app_server.rs` |
| Out, source class unresolved | `codex_router_host::managed_app_server::AppServerReadinessError::from` | `codex_router_host::process_group_child::ProcessGroupError` | `codex_router_host::managed_app_server` · DOT names the canonical owner; explicit declaration file unavailable | `process_group_child.rs` |
| Out, source class unresolved | `codex_router_host::managed_app_server::AppServerReadinessError::source` | `codex_router_host::managed_app_server::AppServerReadinessError` | `codex_router_host::managed_app_server` · DOT names the canonical owner; explicit declaration file unavailable | `managed_app_server.rs` |
| Out, source class unresolved | `codex_router_host::operation_machines::custody_machine::OperationCustodyMachine::Effect` | `codex_router_host::operation_machines::custody_machine::CustodyEffect` | `codex_router_host::operation_machines::custody_machine` · DOT names the canonical owner; explicit declaration file unavailable | `operation_machines/custody_machine.rs` |
| Out, source class unresolved | `codex_router_host::operation_machines::custody_machine::OperationCustodyMachine::Error` | `codex_router_host::operation_machines::custody_machine::CustodyRefusal` | `codex_router_host::operation_machines::custody_machine` · DOT names the canonical owner; explicit declaration file unavailable | `operation_machines/custody_machine.rs` |
| Out, source class unresolved | `codex_router_host::operation_machines::custody_machine::OperationCustodyMachine::Event` | `codex_router_host::operation_machines::custody_machine::CustodyEvent` | `codex_router_host::operation_machines::custody_machine` · DOT names the canonical owner; explicit declaration file unavailable | `operation_machines/custody_machine.rs` |
| Out, source class unresolved | `codex_router_host::operation_machines::custody_machine::OperationCustodyMachine::State` | `codex_router_host::operation_machines::custody_machine::OperationCustody` | `codex_router_host::operation_machines::custody_machine` · DOT names the canonical owner; explicit declaration file unavailable | `operation_machines/custody_machine.rs` |
| Out, source class unresolved | `codex_router_host::operation_machines::operation_record_machine::OperationRecordMachine::Effect` | `codex_router_host::operation_machines::operation_record_machine::OperationRecordEffect` | `codex_router_host::operation_machines::operation_record_machine` · DOT names the canonical owner; explicit declaration file unavailable | `operation_machines/operation_record_machine.rs` |
| Out, source class unresolved | `codex_router_host::operation_machines::operation_record_machine::OperationRecordMachine::Error` | `codex_router_host::operation_machines::operation_record_machine::OperationRecordRefusal` | `codex_router_host::operation_machines::operation_record_machine` · DOT names the canonical owner; explicit declaration file unavailable | `operation_machines/operation_record_machine.rs` |
| Out, source class unresolved | `codex_router_host::operation_machines::operation_record_machine::OperationRecordMachine::Event` | `codex_router_host::operation_machines::operation_record_machine::OperationRecordEvent` | `codex_router_host::operation_machines::operation_record_machine` · DOT names the canonical owner; explicit declaration file unavailable | `operation_machines/operation_record_machine.rs` |
| Out, source class unresolved | `codex_router_host::operation_machines::operation_record_machine::OperationRecordMachine::State` | `codex_router_host::operation_machines::operation_record_machine::OperationRecord` | `codex_router_host::operation_machines::operation_record_machine` · DOT names the canonical owner; explicit declaration file unavailable | `operation_machines/operation_record_machine.rs` |
| Out, source class unresolved | `codex_router_host::operation_machines::uncertainty_cell_machine::UncertaintyCellMachine::Effect` | `codex_router_host::operation_machines::uncertainty_cell_machine::UncertaintyEffect` | `codex_router_host::operation_machines::uncertainty_cell_machine` · DOT names the canonical owner; explicit declaration file unavailable | `operation_machines/uncertainty_cell_machine.rs` |
| Out, source class unresolved | `codex_router_host::operation_machines::uncertainty_cell_machine::UncertaintyCellMachine::Error` | `codex_router_host::operation_machines::uncertainty_cell_machine::UncertaintyRefusal` | `codex_router_host::operation_machines::uncertainty_cell_machine` · DOT names the canonical owner; explicit declaration file unavailable | `operation_machines/uncertainty_cell_machine.rs` |
| Out, source class unresolved | `codex_router_host::operation_machines::uncertainty_cell_machine::UncertaintyCellMachine::Event` | `codex_router_host::operation_machines::uncertainty_cell_machine::UncertaintyEvent` | `codex_router_host::operation_machines::uncertainty_cell_machine` · DOT names the canonical owner; explicit declaration file unavailable | `operation_machines/uncertainty_cell_machine.rs` |
| Out, source class unresolved | `codex_router_host::operation_machines::uncertainty_cell_machine::UncertaintyCellMachine::State` | `codex_router_host::operation_machines::uncertainty_cell_machine::UnknownOutcomes` | `codex_router_host::operation_machines::uncertainty_cell_machine` · DOT names the canonical owner; explicit declaration file unavailable | `operation_machines/uncertainty_cell_machine.rs` |
| Out, source class unresolved | `codex_router_host::operator_connection::OperatorConnectionError::fmt` | `codex_router_host::operator_connection::OperatorConnectionError` | `codex_router_host::operator_connection` · no unique declaration file emitted or mapped | `operator_connection.rs` |
| Out, source class unresolved | `codex_router_host::operator_connection::OperatorConnectionError::from` | `codex_router_host::operator_connection::OperatorConnectionError` | `codex_router_host::operator_connection` · DOT names the canonical owner; explicit declaration file unavailable | `operator_connection.rs` |
| Out, source class unresolved | `codex_router_host::operator_connection::OperatorConnectionError::from` | `codex_router_host::operator_messages::OperatorProtocolError` | `codex_router_host::operator_connection` · DOT names the canonical owner; explicit declaration file unavailable | `operator_messages.rs` |
| Out, source class unresolved | `codex_router_host::operator_connection::OperatorConnectionError::source` | `codex_router_host::operator_connection::OperatorConnectionError` | `codex_router_host::operator_connection` · DOT names the canonical owner; explicit declaration file unavailable | `operator_connection.rs` |
| Out, source class unresolved | `codex_router_host::operator_messages::FrameEnvelope::deserialize` | `codex_router_host::operator_messages::FrameEnvelope` | `codex_router_host::operator_messages` · DOT names the canonical owner; explicit declaration file unavailable | `operator_messages.rs` |
| Out, source class unresolved | `codex_router_host::operator_messages::FrameEnvelope::serialize` | `codex_router_host::operator_messages::FrameEnvelope` | `codex_router_host::operator_messages` · DOT names the canonical owner; explicit declaration file unavailable | `operator_messages.rs` |
| Out, source class unresolved | `codex_router_host::operator_messages::HostProgress::deserialize` | `codex_router_host::operator_messages::HostProgress` | `codex_router_host::operator_messages` · DOT names the canonical owner; explicit declaration file unavailable | `operator_messages.rs` |
| Out, source class unresolved | `codex_router_host::operator_messages::HostProgress::serialize` | `codex_router_host::operator_messages::HostProgress` | `codex_router_host::operator_messages` · DOT names the canonical owner; explicit declaration file unavailable | `operator_messages.rs` |
| Out, source class unresolved | `codex_router_host::operator_messages::HostTerminalResponse::deserialize` | `codex_router_host::operator_messages::HostTerminalResponse` | `codex_router_host::operator_messages` · DOT names the canonical owner; explicit declaration file unavailable | `operator_messages.rs` |
| Out, source class unresolved | `codex_router_host::operator_messages::HostTerminalResponse::serialize` | `codex_router_host::operator_messages::HostTerminalResponse` | `codex_router_host::operator_messages` · DOT names the canonical owner; explicit declaration file unavailable | `operator_messages.rs` |
| Out, source class unresolved | `codex_router_host::operator_messages::OperatorFrame::deserialize` | `codex_router_host::operator_messages::OperatorFrame` | `codex_router_host::operator_messages` · DOT names the canonical owner; explicit declaration file unavailable | `operator_messages.rs` |
| Out, source class unresolved | `codex_router_host::operator_messages::OperatorFrame::serialize` | `codex_router_host::operator_messages::OperatorFrame` | `codex_router_host::operator_messages` · DOT names the canonical owner; explicit declaration file unavailable | `operator_messages.rs` |
| Out, source class unresolved | `codex_router_host::operator_messages::OperatorProtocolError::fmt` | `codex_router_host::operator_messages::OperatorProtocolError` | `codex_router_host::operator_messages` · no unique declaration file emitted or mapped | `operator_messages.rs` |
| Out, source class unresolved | `codex_router_host::operator_messages::OperatorProtocolError::from` | `codex_router_host::operator_messages::OperatorProtocolError` | `codex_router_host::operator_messages` · DOT names the canonical owner; explicit declaration file unavailable | `operator_messages.rs` |
| Out, source class unresolved | `codex_router_host::operator_messages::OperatorProtocolError::source` | `codex_router_host::operator_messages::OperatorProtocolError` | `codex_router_host::operator_messages` · DOT names the canonical owner; explicit declaration file unavailable | `operator_messages.rs` |
| Out, source class unresolved | `codex_router_host::operator_messages::OperatorRequest::deserialize` | `codex_router_host::operator_messages::OperatorRequest` | `codex_router_host::operator_messages` · DOT names the canonical owner; explicit declaration file unavailable | `operator_messages.rs` |
| Out, source class unresolved | `codex_router_host::operator_messages::OperatorRequest::serialize` | `codex_router_host::operator_messages::OperatorRequest` | `codex_router_host::operator_messages` · DOT names the canonical owner; explicit declaration file unavailable | `operator_messages.rs` |
| Out, source class unresolved | `codex_router_host::operator_messages::RequestEnvelope::deserialize` | `codex_router_host::operator_messages::RequestEnvelope` | `codex_router_host::operator_messages` · DOT names the canonical owner; explicit declaration file unavailable | `operator_messages.rs` |
| Out, source class unresolved | `codex_router_host::operator_messages::RequestEnvelope::serialize` | `codex_router_host::operator_messages::RequestEnvelope` | `codex_router_host::operator_messages` · DOT names the canonical owner; explicit declaration file unavailable | `operator_messages.rs` |
| Out, source class unresolved | `codex_router_host::operator_messages::TerminalClassification::deserialize` | `codex_router_host::operator_messages::TerminalClassification` | `codex_router_host::operator_messages` · DOT names the canonical owner; explicit declaration file unavailable | `operator_messages.rs` |
| Out, source class unresolved | `codex_router_host::operator_messages::TerminalClassification::serialize` | `codex_router_host::operator_messages::TerminalClassification` | `codex_router_host::operator_messages` · DOT names the canonical owner; explicit declaration file unavailable | `operator_messages.rs` |
| Out, source class unresolved | `codex_router_host::owned_router::RouterShutdownError::fmt` | `codex_router_host::owned_router::RouterShutdownError` | `codex_router_host::owned_router` · no unique declaration file emitted or mapped | `owned_router.rs` |
| Out, source class unresolved | `codex_router_host::owned_router::RouterShutdownError::from` | `codex_router_host::owned_router::RouterShutdownError` | `codex_router_host::owned_router` · DOT names the canonical owner; explicit declaration file unavailable | `owned_router.rs` |
| Out, source class unresolved | `codex_router_host::owned_router::RouterShutdownError::from` | `codex_router_host::process_group_child::ProcessGroupError` | `codex_router_host::owned_router` · DOT names the canonical owner; explicit declaration file unavailable | `process_group_child.rs` |
| Out, source class unresolved | `codex_router_host::owned_router::RouterShutdownError::source` | `codex_router_host::owned_router::RouterShutdownError` | `codex_router_host::owned_router` · DOT names the canonical owner; explicit declaration file unavailable | `owned_router.rs` |
| Out, source class unresolved | `codex_router_host::port_configuration::PortConfigurationError::fmt` | `codex_router_host::port_configuration::PortConfigurationError` | `codex_router_host::port_configuration` · no unique declaration file emitted or mapped | `port_configuration.rs` |
| Out, source class unresolved | `codex_router_host::port_configuration::PortConfigurationError::from` | `codex_router_host::port_configuration::PortConfigurationError` | `codex_router_host::port_configuration` · DOT names the canonical owner; explicit declaration file unavailable | `port_configuration.rs` |
| Out, source class unresolved | `codex_router_host::port_configuration::PortConfigurationError::from` | `codex_router_host::router_settings::RouterSettingsError` | `codex_router_host::port_configuration` · DOT names the canonical owner; explicit declaration file unavailable | `router_settings.rs` |
| Out, source class unresolved | `codex_router_host::port_configuration::PortConfigurationError::source` | `codex_router_host::port_configuration::PortConfigurationError` | `codex_router_host::port_configuration` · DOT names the canonical owner; explicit declaration file unavailable | `port_configuration.rs` |
| Out, source class unresolved | `codex_router_host::port_configuration::PortSettingsSection::deserialize` | `codex_router_host::port_configuration::PortSettingsSection` | `codex_router_host::port_configuration` · DOT names the canonical owner; explicit declaration file unavailable | `port_configuration.rs` |
| Out, source class unresolved | `codex_router_host::process_group_child::ProcessGroupError::fmt` | `codex_router_host::process_group_child::ProcessGroupError` | `codex_router_host::process_group_child` · no unique declaration file emitted or mapped | `process_group_child.rs` |
| Out, source class unresolved | `codex_router_host::process_group_child::ProcessGroupError::source` | `codex_router_host::process_group_child::ProcessGroupError` | `codex_router_host::process_group_child` · DOT names the canonical owner; explicit declaration file unavailable | `process_group_child.rs` |
| Out, source class unresolved | `codex_router_host::provider_acp_delivery_route::provider_active_turn_cancel::ProviderCancelActiveTurnError::fmt` | `codex_router_host::provider_acp_delivery_route::provider_active_turn_cancel::ProviderCancelActiveTurnError` | `codex_router_host::provider_acp_delivery_route::provider_active_turn_cancel` · no unique declaration file emitted or mapped | `provider_acp_delivery_route/provider_active_turn_cancel.rs` |
| Out, source class unresolved | `codex_router_host::provider_acp_delivery_route::provider_content_commands::ProviderPromptContentsError::fmt` | `codex_router_host::provider_acp_delivery_route::provider_content_commands::ProviderPromptContentsError` | `codex_router_host::provider_acp_delivery_route::provider_content_commands` · no unique declaration file emitted or mapped | `provider_acp_delivery_route/provider_content_commands.rs` |
| Out, source class unresolved | `codex_router_host::provider_acp_delivery_route::provider_content_commands::ProviderPromptContentsError::from` | `codex_router_host::provider_acp_delivery_route::provider_content_commands::ProviderPromptContentsError` | `codex_router_host::provider_acp_delivery_route::provider_content_commands` · DOT names the canonical owner; explicit declaration file unavailable | `provider_acp_delivery_route/provider_content_commands.rs` |
| Out, source class unresolved | `codex_router_host::provider_acp_delivery_route::provider_content_commands::ProviderPromptContentsError::from` | `codex_router_host::provider_acp_delivery_route::provider_content_commands::ProviderQueueAdmissionError` | `codex_router_host::provider_acp_delivery_route::provider_content_commands` · DOT names the canonical owner; explicit declaration file unavailable | `provider_acp_delivery_route/provider_content_commands.rs` |
| Out, source class unresolved | `codex_router_host::provider_acp_delivery_route::provider_content_commands::ProviderPromptContentsError::source` | `codex_router_host::provider_acp_delivery_route::provider_content_commands::ProviderPromptContentsError` | `codex_router_host::provider_acp_delivery_route::provider_content_commands` · DOT names the canonical owner; explicit declaration file unavailable | `provider_acp_delivery_route/provider_content_commands.rs` |
| Out, source class unresolved | `codex_router_host::provider_acp_delivery_route::provider_content_commands::ProviderQueueAdmissionError::fmt` | `codex_router_host::provider_acp_delivery_route::provider_content_commands::ProviderQueueAdmissionError` | `codex_router_host::provider_acp_delivery_route::provider_content_commands` · no unique declaration file emitted or mapped | `provider_acp_delivery_route/provider_content_commands.rs` |
| Out, source class unresolved | `codex_router_host::provider_acp_delivery_route::provider_content_commands::ProviderSteerContentsError::fmt` | `codex_router_host::provider_acp_delivery_route::provider_content_commands::ProviderSteerContentsError` | `codex_router_host::provider_acp_delivery_route::provider_content_commands` · no unique declaration file emitted or mapped | `provider_acp_delivery_route/provider_content_commands.rs` |
| Out, source class unresolved | `codex_router_host::provider_acp_delivery_route::provider_content_commands::ProviderSteerContentsError::from` | `acp_client_runtime::provider_client_contract::ExternalProviderRuntimeError` | `codex_router_host::provider_acp_delivery_route::provider_content_commands` · DOT names the canonical owner; explicit declaration file unavailable | acp_client_runtime |
| Out, source class unresolved | `codex_router_host::provider_acp_delivery_route::provider_content_commands::ProviderSteerContentsError::from` | `codex_router_host::provider_acp_delivery_route::provider_content_commands::ProviderQueueAdmissionError` | `codex_router_host::provider_acp_delivery_route::provider_content_commands` · DOT names the canonical owner; explicit declaration file unavailable | `provider_acp_delivery_route/provider_content_commands.rs` |
| Out, source class unresolved | `codex_router_host::provider_acp_delivery_route::provider_content_commands::ProviderSteerContentsError::from` | `codex_router_host::provider_acp_delivery_route::provider_content_commands::ProviderSteerContentsError` | `codex_router_host::provider_acp_delivery_route::provider_content_commands` · DOT names the canonical owner; explicit declaration file unavailable | `provider_acp_delivery_route/provider_content_commands.rs` |
| Out, source class unresolved | `codex_router_host::provider_acp_delivery_route::provider_content_commands::ProviderSteerContentsError::source` | `codex_router_host::provider_acp_delivery_route::provider_content_commands::ProviderSteerContentsError` | `codex_router_host::provider_acp_delivery_route::provider_content_commands` · DOT names the canonical owner; explicit declaration file unavailable | `provider_acp_delivery_route/provider_content_commands.rs` |
| Out, source class unresolved | `codex_router_host::provider_cache_warm::cache_warm_machine::CacheWarmMachine::Effect` | `codex_router_host::provider_cache_warm::cache_warm_machine::CacheWarmEffect` | `codex_router_host::provider_cache_warm::cache_warm_machine` · DOT names the canonical owner; explicit declaration file unavailable | `provider_cache_warm/cache_warm_machine.rs` |
| Out, source class unresolved | `codex_router_host::provider_cache_warm::cache_warm_machine::CacheWarmMachine::Error` | `codex_router_host::provider_cache_warm::cache_warm_machine::CacheWarmRefusal` | `codex_router_host::provider_cache_warm::cache_warm_machine` · DOT names the canonical owner; explicit declaration file unavailable | `provider_cache_warm/cache_warm_machine.rs` |
| Out, source class unresolved | `codex_router_host::provider_cache_warm::cache_warm_machine::CacheWarmMachine::Event` | `codex_router_host::provider_cache_warm::cache_warm_machine::CacheWarmEvent` | `codex_router_host::provider_cache_warm::cache_warm_machine` · DOT names the canonical owner; explicit declaration file unavailable | `provider_cache_warm/cache_warm_machine.rs` |
| Out, source class unresolved | `codex_router_host::provider_cache_warm::cache_warm_machine::CacheWarmMachine::State` | `codex_router_host::provider_cache_warm::cache_warm_machine::CacheWarm` | `codex_router_host::provider_cache_warm::cache_warm_machine` · DOT names the canonical owner; explicit declaration file unavailable | `provider_cache_warm/cache_warm_machine.rs` |
| In | `codex_router_host::provider_queue_operation_registry::ProviderQueueCancellationError::fmt` | `codex_router_host::provider_queue_operation_registry::ProviderQueueCancellationError` | `codex_router_host::provider_queue_operation_registry` · no unique declaration file emitted or mapped | `provider_queue_operation_registry.rs` |
| Out, source class unresolved | `codex_router_host::provider_settings_section::CacheWarmSetting::deserialize` | `codex_router_host::provider_settings_section::CacheWarmSetting` | `codex_router_host::provider_settings_section` · DOT names the canonical owner; explicit declaration file unavailable | `provider_settings_section.rs` |
| Out, source class unresolved | `codex_router_host::provider_settings_section::CacheWarmSetting::serialize` | `codex_router_host::provider_settings_section::CacheWarmSetting` | `codex_router_host::provider_settings_section` · DOT names the canonical owner; explicit declaration file unavailable | `provider_settings_section.rs` |
| Out, source class unresolved | `codex_router_host::provider_settings_section::ProviderConfigurationEntries::deserialize` | `codex_router_host::provider_settings_section::ProviderConfigurationEntries` | `codex_router_host::provider_settings_section` · DOT names the canonical owner; explicit declaration file unavailable | `provider_settings_section.rs` |
| Out, source class unresolved | `codex_router_host::provider_settings_section::ProviderConfigurationEntries::serialize` | `codex_router_host::provider_settings_section::ProviderConfigurationEntries` | `codex_router_host::provider_settings_section` · DOT names the canonical owner; explicit declaration file unavailable | `provider_settings_section.rs` |
| Out, source class unresolved | `codex_router_host::provider_settings_section::ProviderConfigurationEntry::deserialize` | `codex_router_host::provider_settings_section::ProviderConfigurationEntry` | `codex_router_host::provider_settings_section` · DOT names the canonical owner; explicit declaration file unavailable | `provider_settings_section.rs` |
| Out, source class unresolved | `codex_router_host::provider_settings_section::ProviderConfigurationEntry::serialize` | `codex_router_host::provider_settings_section::ProviderConfigurationEntry` | `codex_router_host::provider_settings_section` · DOT names the canonical owner; explicit declaration file unavailable | `provider_settings_section.rs` |
| Out, source class unresolved | `codex_router_host::provider_settings_section::ProviderEntries::deserialize` | `codex_router_host::provider_settings_section::ProviderEntries` | `codex_router_host::provider_settings_section` · DOT names the canonical owner; explicit declaration file unavailable | `provider_settings_section.rs` |
| Out, source class unresolved | `codex_router_host::provider_settings_section::ProviderEntries::serialize` | `codex_router_host::provider_settings_section::ProviderEntries` | `codex_router_host::provider_settings_section` · DOT names the canonical owner; explicit declaration file unavailable | `provider_settings_section.rs` |
| Out, source class unresolved | `codex_router_host::provider_test_support::bind_scripted_provider` | `acp_client_runtime::provider_behavior::ProviderBehavior` | `codex_router_host` · DOT names the canonical owner; explicit declaration file unavailable | acp_client_runtime |
| Out, source class unresolved | `codex_router_host::provider_test_support::bind_scripted_provider` | `acp_client_runtime::provider_client_contract::ExternalProviderLaunch` | `codex_router_host` · DOT names the canonical owner; explicit declaration file unavailable | acp_client_runtime |
| Out, source class unresolved | `codex_router_host::provider_test_support::bind_scripted_provider` | `acp_client_runtime::provider_client_contract::ExternalProviderRuntimeError` | `codex_router_host` · DOT names the canonical owner; explicit declaration file unavailable | acp_client_runtime |
| Out, source class unresolved | `codex_router_host::recipient_codex_inventory::LoadedThreads::deserialize` | `codex_router_host::recipient_codex_inventory::LoadedThreads` | `codex_router_host::recipient_codex_inventory` · DOT names the canonical owner; explicit declaration file unavailable | `recipient_codex_inventory.rs` |
| Out, source class unresolved | `codex_router_host::router_compatibility::RouterProbeError::fmt` | `codex_router_host::router_compatibility::RouterProbeError` | `codex_router_host::router_compatibility` · no unique declaration file emitted or mapped | `router_compatibility.rs` |
| Out, source class unresolved | `codex_router_host::router_compatibility::RouterProbeError::source` | `codex_router_host::router_compatibility::RouterProbeError` | `codex_router_host::router_compatibility` · DOT names the canonical owner; explicit declaration file unavailable | `router_compatibility.rs` |
| Out, source class unresolved | `codex_router_host::router_executable_observation::VersionProbeError::fmt` | `codex_router_host::router_executable_observation::VersionProbeError` | `codex_router_host::router_executable_observation` · no unique declaration file emitted or mapped | `router_executable_observation.rs` |
| Out, source class unresolved | `codex_router_host::router_executable_observation::VersionProbeError::source` | `codex_router_host::router_executable_observation::VersionProbeError` | `codex_router_host::router_executable_observation` · DOT names the canonical owner; explicit declaration file unavailable | `router_executable_observation.rs` |
| Out, source class unresolved | `codex_router_host::router_settings::RouterSettingsError::fmt` | `codex_router_host::router_settings::RouterSettingsError` | `codex_router_host::router_settings` · no unique declaration file emitted or mapped | `router_settings.rs` |
| Out, source class unresolved | `codex_router_host::router_settings::RouterSettingsError::source` | `codex_router_host::router_settings::RouterSettingsError` | `codex_router_host::router_settings` · DOT names the canonical owner; explicit declaration file unavailable | `router_settings.rs` |
| Out, source class unresolved | `codex_router_host::router_settings::RouterSettingsSection::fmt` | `codex_router_host::router_settings::RouterSettingsSection` | `codex_router_host::router_settings` · no unique declaration file emitted or mapped | `router_settings.rs` |
| Out, source class unresolved | `codex_router_host::session_owner_door::OwnerDoorError::from` | `acp_client_runtime::session_owner_task::OwnerMailboxUnavailable` | `codex_router_host::session_owner_door` · DOT names the canonical owner; explicit declaration file unavailable | acp_client_runtime |
| Out | `codex_router_host::session_owner_execution::SessionOwnerExecution` | `codex_router_host::session_owner_preparation_fixture::PreparationFixture` | `session_owner_execution.rs` | `codex_router_host` · DOT names the canonical owner; explicit declaration file unavailable |
| In | `codex_router_host::session_owner_registry::SessionOwnerRegistryError::from` | `codex_router_host::session_store_lane::SessionStoreOfferError` | `codex_router_host::session_owner_registry` · DOT names the canonical owner; explicit declaration file unavailable | `session_store_lane.rs` |
| Out | `codex_router_host::session_store_lane::SessionStoreLane` | `codex_router_host::binding_store_fixture::BindingFixtureWait` | `session_store_lane.rs` | `codex_router_host` · DOT names the canonical owner; explicit declaration file unavailable |
| In | `codex_router_host::session_store_lane::SessionStoreOfferError::fmt` | `codex_router_host::session_store_lane::SessionStoreOfferError` | `codex_router_host::session_store_lane` · no unique declaration file emitted or mapped | `session_store_lane.rs` |
| In | `codex_router_host::session_store_lane::SessionStoreWaitError::fmt` | `codex_router_host::session_store_lane::SessionStoreWaitError` | `codex_router_host::session_store_lane` · no unique declaration file emitted or mapped | `session_store_lane.rs` |
| In | `codex_router_host::session_store_lane::SessionStoreWaitError::from` | `codex_router_host::session_store_lane::SessionStoreWaitError` | `codex_router_host::session_store_lane` · DOT names the canonical owner; explicit declaration file unavailable | `session_store_lane.rs` |
| In | `codex_router_host::session_store_lane::SessionStoreWaitError::source` | `codex_router_host::session_store_lane::SessionStoreWaitError` | `codex_router_host::session_store_lane` · DOT names the canonical owner; explicit declaration file unavailable | `session_store_lane.rs` |
| Out, source class unresolved | `codex_router_host::tailscale_exposure::mcp_readiness::EndpointAnswer::deserialize` | `codex_router_host::tailscale_exposure::mcp_readiness::EndpointAnswer` | `codex_router_host::tailscale_exposure::mcp_readiness` · DOT names the canonical owner; explicit declaration file unavailable | `tailscale_exposure/mcp_readiness.rs` |
| Out, source class unresolved | `codex_router_host::tailscale_exposure::mcp_readiness::ReadinessTransportFailure::fmt` | `codex_router_host::tailscale_exposure::mcp_readiness::ReadinessTransportFailure` | `codex_router_host::tailscale_exposure::mcp_readiness` · no unique declaration file emitted or mapped | `tailscale_exposure/mcp_readiness.rs` |
| Out, source class unresolved | `codex_router_host::tailscale_exposure::mcp_readiness::RpcEnvelope::deserialize` | `codex_router_host::tailscale_exposure::mcp_readiness::RpcEnvelope` | `codex_router_host::tailscale_exposure::mcp_readiness` · DOT names the canonical owner; explicit declaration file unavailable | `tailscale_exposure/mcp_readiness.rs` |
| Out, source class unresolved | `codex_router_host::tailscale_exposure::mcp_readiness::RpcFailure::deserialize` | `codex_router_host::tailscale_exposure::mcp_readiness::RpcFailure` | `codex_router_host::tailscale_exposure::mcp_readiness` · DOT names the canonical owner; explicit declaration file unavailable | `tailscale_exposure/mcp_readiness.rs` |
| Out, source class unresolved | `codex_router_host::tailscale_exposure::mcp_readiness::RpcOutcome::deserialize` | `codex_router_host::tailscale_exposure::mcp_readiness::RpcOutcome` | `codex_router_host::tailscale_exposure::mcp_readiness` · DOT names the canonical owner; explicit declaration file unavailable | `tailscale_exposure/mcp_readiness.rs` |
| Out, source class unresolved | `codex_router_host::tailscale_exposure::mcp_readiness::ToolInventory::deserialize` | `codex_router_host::tailscale_exposure::mcp_readiness::ToolInventory` | `codex_router_host::tailscale_exposure::mcp_readiness` · DOT names the canonical owner; explicit declaration file unavailable | `tailscale_exposure/mcp_readiness.rs` |
| Out, source class unresolved | `codex_router_host::tailscale_exposure::mcp_readiness::ToolName::deserialize` | `codex_router_host::tailscale_exposure::mcp_readiness::ToolName` | `codex_router_host::tailscale_exposure::mcp_readiness` · DOT names the canonical owner; explicit declaration file unavailable | `tailscale_exposure/mcp_readiness.rs` |
| Out, source class unresolved | `codex_router_host::tailscale_status::BackendState::deserialize` | `codex_router_host::tailscale_status::BackendState` | `codex_router_host::tailscale_status` · DOT names the canonical owner; explicit declaration file unavailable | `tailscale_status.rs` |
| Out, source class unresolved | `codex_router_host::tailscale_status::NodeIdentity::deserialize` | `codex_router_host::tailscale_status::NodeIdentity` | `codex_router_host::tailscale_status` · DOT names the canonical owner; explicit declaration file unavailable | `tailscale_status.rs` |
| Out, source class unresolved | `codex_router_host::tailscale_status::NodeStatus::deserialize` | `codex_router_host::tailscale_status::NodeStatus` | `codex_router_host::tailscale_status` · DOT names the canonical owner; explicit declaration file unavailable | `tailscale_status.rs` |
| Out, source class unresolved | `codex_router_host::tailscale_status::ProxyHandler::deserialize` | `codex_router_host::tailscale_status::ProxyHandler` | `codex_router_host::tailscale_status` · DOT names the canonical owner; explicit declaration file unavailable | `tailscale_status.rs` |
| Out, source class unresolved | `codex_router_host::tailscale_status::ServeStatus::deserialize` | `codex_router_host::tailscale_status::ServeStatus` | `codex_router_host::tailscale_status` · DOT names the canonical owner; explicit declaration file unavailable | `tailscale_status.rs` |
| Out, source class unresolved | `codex_router_host::tailscale_status::TcpHandler::deserialize` | `codex_router_host::tailscale_status::TcpHandler` | `codex_router_host::tailscale_status` · DOT names the canonical owner; explicit declaration file unavailable | `tailscale_status.rs` |
| Out, source class unresolved | `codex_router_host::tailscale_status::WebHandler::deserialize` | `codex_router_host::tailscale_status::WebHandler` | `codex_router_host::tailscale_status` · DOT names the canonical owner; explicit declaration file unavailable | `tailscale_status.rs` |

Every unresolved node location, module-file candidate and raw graph checksum is retained separately in [node-attribution.json](node-attribution.json) and [graph-digests.txt](graph-digests.txt).
