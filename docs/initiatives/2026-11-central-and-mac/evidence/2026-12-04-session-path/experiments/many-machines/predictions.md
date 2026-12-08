# Predictions before the multi-machine native experiment

- INFERRED. Stock OpenCode has one endpoint, one session-ID namespace and location-scoped catalogs. Two authority sessions with the same raw ID will collapse or cross-route unless the shim assigns distinct stable client IDs.
- INFERRED. A machine-qualified synthetic location/project can provide separate model, agent and working-directory scope. Global UI state and the default new-session route still need an explicit selected machine.
- INFERRED. Session recency based on skewed raw machine timestamps will misorder sessions across machines. A Router/Central order or an explicitly defined common ordering is required; lexical client IDs are not a cross-machine ordering guarantee.
- INFERRED. The local SSE connection can remain connected while one machine is offline. The stock client has no per-machine online bit, so a cached session needs a scoped plugin notice and local action gate. Other machines should remain independent.
- INFERRED. The shim must consistently translate session IDs, parent/root IDs, location, permission/action and row references on both reads/events and outbound actions. A session-scoped row alias must preserve transcript placement order, including revert boundaries and optimistic client IDs.
- INFERRED. A plugin can make machine choice explicit by routing a selected synthetic location and initiating new session with a scoped machine contract. I expect a bare stock new-session command from Home to use the default location rather than infer a desired machine.
