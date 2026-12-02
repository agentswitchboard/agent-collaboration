# UW-21 · croner's `jiff` feature is built on jiff 0.2

**In place.** `croner` 4.0.0 is the cron parser behind `agent-automation`'s schedule rules. Its `jiff` feature depends on `jiff ^0.2` (`jiff = { version = "0.2.35", default-features = false, features = ["alloc"] }` in its manifest), while our time-zone handling moved to `jiff` 1.0.1 when `chrono-tz` (unmaintained, RUSTSEC-2026-0555) left the normal dependency tree. The two `jiff` lines are distinct crates: a `jiff` 1 `Zoned` cannot be handed to croner, and croner's `jiff` 0.2 types cannot leave it.

Our fix keeps croner and both `jiff` lines, and confines `jiff` 0.2 to one private module:

- the workspace renames the second line `jiff-croner = { package = "jiff", version = "=0.2.37", default-features = false, features = ["alloc"] }`, and only `agent-automation` depends on it;
- `jiff` 1 is also `default-features = false, features = ["alloc"]`. Neither line reads the host's `/usr/share/zoneinfo` or bundles a database of its own, so native Tokio hosts, minimal containers and the Cloudflare Worker all read the same zone rules;
- the one database is `jiff-tzdb = "=1.0.0"` (IANA 2026f), a direct dependency of `agent-automation` only;
- `agent-automation/src/timing_calculation/croner_seam.rs` (a private `mod croner_seam`) is the only file that names `jiff_croner`. It looks the zone up once with `jiff_tzdb::get`, which matches ASCII case-insensitively, and refuses any name whose canonical spelling differs from the request (`america/toronto`, for example; a link such as `Canada/Eastern` is its own entry and is accepted). It then builds `jiff::tz::TimeZone::tzif` and `jiff_croner::tz::TimeZone::tzif` from the same TZif bytes. Only those bytes, the zone name and a Unix timestamp (seconds and nanoseconds) cross the seam.

`Cargo.lock` still lists `jiff-tzdb` 0.1.8 (behind `jiff-tzdb-platform` 0.1.3), as it did before this workaround. `serde_with`'s `std` feature names `jiff_0_2?/tzdb-bundle-platform` as a weak feature, and Cargo's lockfile resolution keeps weak-referenced optional dependencies. `serde_with`'s `jiff_0_2` feature is off here, so no build compiles it: `cargo tree -i jiff-tzdb@0.1.8 --target all -e all --all-features` prints nothing, and `cargo tree -i jiff-tzdb@1.0.0 --target all` shows only `agent-automation`.

[Seam](../../crates/agent-automation/src/timing_calculation/croner_seam.rs) · [Seam tests](../../crates/agent-automation/src/timing_calculation/croner_seam_test.rs) · [DST tests](../../crates/agent-automation/tests/integration/timing_daylight_saving.rs).

To reproduce, give croner a `jiff` 1 value: `cron.find_next_occurrence(&jiff::Zoned::now(), false)` does not compile, because croner's `find_next_occurrence` takes a `jiff` 0.2 `Zoned`. `croner_seam_test.rs` proves an instant crosses the seam unchanged on each daylight-saving edge, that a cron across the seam answers on both edges, that unknown and miscased zone names are refused while a link is accepted, and that leap seconds and pre-1970 instants convert between chrono and `jiff` exactly. The Tokio and workerd cases `mail::timing_contract::daylight_saving` admit and fire a New York cron across a spring-forward gap through each host's real alarm.

On croner upgrades, check whether croner offers a `jiff` 1 feature. Remove this workaround (`croner_seam`, the `jiff-croner` dependency and its workspace entry) when it does: call croner with `jiff` 1 values directly and keep the seam's tests as tests of the calculation. Keep zones coming from the one embedded `jiff-tzdb`, not from host zoneinfo.
