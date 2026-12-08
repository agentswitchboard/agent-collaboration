# Lead check: the held copy after offline expiry or withdrawal (record Sol, round 5)

Checked 2026-12-05 01:42 by the M3/M4 Lead. The Sol's findings are in FINDINGS.md; its links into `code/` point at the working folder `tmp/2026-12-04-experiments/record/round5/`.

## What I did myself

1. **Reran all three cells** (`cases.ts offline`, `cases.ts recovery`, `bench.ts`), machine load 13 to 17. Both case suites passed with their required failing controls. I compared every case's outcome fields with the Sol's recorded ones: **9 of 9 cases the same** (`lead-rerun/`).

| Case | Outcome in my rerun |
|---|---|
| Lease of 500 ms expires offline | new reads denied at the deadline; the file on disk unchanged (still sealed); a view already handed out still readable; a copy of the key taken earlier still opens it |
| Device's clock set back 10 s | still expired, because the gate uses a clock that cannot be set back; the control using the wall clock served the page |
| Idle lease of 200 ms, native timer | the view our code owns was cleared; a view our code does not own stayed visible |
| Two machines, leases 400 ms and 1,500 ms | the first denied, the second still readable; one machine's key cannot open the other's page; a shared deadline (control) leaked the first |
| Search and scrollback after expiry | 2 hits before, 0 after; older page refused; a plain search index (control) still returned a hit; the terminal's own scrollback still readable |
| Tampered coverage | refused |
| Withdrawn while connected | reads denied; a late "allow" could not restore it; a screen our code does not own kept its text (control) |
| Withdrawn while offline, then back | readable until it hears; on return a checking state hides the view, then denial clears it; skipping the check (control) kept reading |
| Renewal helper and key holder killed | the old deadline stood; an optimistic renewal (control) kept reading; with the key holder dead the sealed file cannot be opened offline |

2. **Timing on this Mac, mine** (128 paired samples; typical): sealing added 21 µs to a switch to a held session (42 against 63 µs), 13 µs to reopening the cache file, 96 µs to writing a live page (156 against 249 µs), and nothing measurable to a renewal. A fresh shim reopened in about 11.2 ms sealed or not, with one sealed sample at 234 ms. The Sol's: 22 to 24 µs on a switch, 16 µs on reopen.
3. **Read the source extracts as the Sol fetched them** (not fetched again by me): Apple's note that a device-only passcode-set keychain item never migrates and is deleted if the passcode is disabled; technical note TN3137 on the Mac's two keychains, that the newer one needs signed entitlements and an app-like bundle, which a plain command-line tool does not have; that the Secure Enclave only holds keys it created (P-256); QA1838 on the background snapshot; and the kernel header line saying the continuous clock advances during sleep. And the client's `data.ts:689` (the delete path skips a session with something still in its outbox).

## What I accept

- A device that is offline cannot hear a withdrawal. The most that can be promised is that **new reads stop when a lease already held runs out**, on a reader that cooperates, with a clock that cannot be set back.
- A copy of the key or of the text taken earlier is outside any such promise. So are the terminal's scrollback, a screen recording, the clipboard and an export.
- The lease is the tradeoff: the same number is how long a withdrawn device can keep reading and how long a person offline can read their own session.
- Sealing the held copy costs microseconds here; it does not change how a held switch or an offline reopen feels on this Mac.
- The unchanged client keeps rows it has already loaded when a later read is refused; to remove them from the screen the shim must replace the view or restart the client's store.

## Limits

- A test store and a test key holder in one user session on one Mac. No keychain, no Secure Enclave, no phone, no real suspend and wake, no sign-in.
- "Cleared" means our code released its copy; it is not secure erasure.
- What is promised to a person about a held copy is a security boundary and the owner's to set. Nothing here chooses a lease length.
