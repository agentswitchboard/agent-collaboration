//! Original test roots retain their case namespaces.

use acp_client_runtime::acp_owner_fixture;
#[path = "../support/provider_behavior.rs"]
mod test_behavior;

mod acp_wire_capture;

mod approval_bridge_handover_wire;
mod approval_bridge_support;
mod approval_bridge_wire;
mod approval_bridge_withdrawal_wire;
mod approval_dispatch_node_tap;
mod approval_offer_cutover;
#[cfg(feature = "test-observation")]
mod approval_request_lifetime;
mod create_settings_order;
mod cursor_model_settings;
mod cursor_plan_approval;
mod cursor_question_roundtrip;
mod cursor_todo_events;
mod history_replay_order;
mod interaction_cancel_wire_order;
mod managed_permission_denial;
mod owner_permission_modes;
mod provider_auth_status;
mod provider_behavior_integration;
mod provider_elicitation;
mod provider_event_overflow;
mod provider_idle_updates;
mod provider_input_events;
mod provider_lifecycle;
mod provider_multiblock_prompt;
mod provider_settings_contract;
mod provider_transport_idle;
mod provider_turn_boundaries;
mod simulated_races;
mod start_mode_outcomes;
mod typed_extension_node_tap;
mod unknown_stop_output;
