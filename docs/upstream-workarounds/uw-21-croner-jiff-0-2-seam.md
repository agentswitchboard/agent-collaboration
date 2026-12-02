# UW-21 · croner's `jiff` feature is built on jiff 0.2

**In place.** `croner` 4.0.0 is the cron parser behind `agent-automation`'s schedule rules. Its `jiff` feature depends on `jiff ^0.2` (`jiff = { version = "0.2.35", default-features = false, features = ["alloc"] }` in its manifest), while our time-zone handling moved to `jiff` 1.0.1 when `chrono-tz` (unmaintained, RUSTSEC-2026-0555) left the normal dependency tree. The two `jiff` lines are distinct crates: a `jiff` 1 `Zoned` cannot be handed to croner, and croner's `jiff` 0.2 types cannot leave it.

Our fix keeps croner and both `jiff` lines, and confines `jiff` 0.2 to one private module:

- the workspace renames the second line `jiff-croner = { package = "jiff", version = "=0.2.37" }`, and only `agent-automation` depends on it;
- `agent-automation/src/timing_calculation/croner_seam.rs` (a private `mod croner_seam`) is the only file that names `jiff_croner`. Only a Unix timestamp (seconds and nanoseconds) and the exact IANA zone name cross it. The zone is validated with `jiff` 1 first: an unknown zone, or a lookup whose canonical name differs from the request (an alias spelled in other case, for example), is refused before croner sees it;
- both lines keep their default features, so on `wasm32` each embeds its own copy of the time-zone database (`tzdb-bundle-platform`). On Unix both read the system `/usr/share/zoneinfo`.

[Seam](../../crates/agent-automation/src/timing_calculation/croner_seam.rs) · [Seam tests](../../crates/agent-automation/src/timing_calculation/croner_seam_test.rs) · [DST tests](../../crates/agent-automation/tests/integration/timing_daylight_saving.rs).

To reproduce, give croner a `jiff` 1 value: `cron.find_next_occurrence(&jiff::Zoned::now(), false)` does not compile, because croner's `find_next_occurrence` takes a `jiff` 0.2 `Zoned`. `croner_seam_test.rs` proves an instant crosses the seam unchanged on each daylight-saving edge, and that a cron across the seam answers on both edges. The Tokio and workerd cases `mail::timing_contract::daylight_saving` admit and fire a New York cron across a spring-forward gap through each host's real alarm.

On croner upgrades, check whether croner offers a `jiff` 1 feature. Remove this workaround (`croner_seam`, the `jiff-croner` dependency and its workspace entry) when it does: call croner with `jiff` 1 values directly and keep the seam's tests as tests of the calculation. Both copies of the time-zone database then become one, which also shrinks the Worker bundle.
