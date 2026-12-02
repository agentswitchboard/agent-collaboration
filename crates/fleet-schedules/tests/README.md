# Schedule tests

Colocated tests cover the reducer, calendar and timing policy, and the S4b schedule and run vocabulary, admission, own-thread ownership, cleanup and both state machines, with Hegel properties over arbitrary event sequences (`s4b_*_test.rs`). The existing native and Worker host integration suites retain the transaction, replay, timer firing and registered discard journeys.
