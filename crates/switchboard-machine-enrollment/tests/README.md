# Integration tests

The signed integration target drives the enrollment client over loopback against
the scripted device-login contract. Poll timing uses the injected manual clock.
The server's recorded request envelopes and a child test's output establish what
can leave the client through those surfaces.

The [pinned Sign-in C5 fixtures](fixtures/sign-in-c5/README.md) supply every
request form and response envelope. The replay checks the original response
bodies and compares all three request forms received on the loopback server.

`refresh_failure_log` answers a refresh in each way that gives no login, and checks the
logged kind, status and retry time, and that no token or answer body is in the log. The
colocated refresh owner log tests do the same for saving, reading back and retiring the
saved login, for a removal that fails before the enrollment is marked unusable instead, and for
the last read after a refused refresh. Both include `captured_log`, which captures every log event and span field of the process, so each case needs its own process: run them under nextest.
`captured_log_test` checks that a secret recorded on a span after it began is found, and that the failure names it without printing it.
