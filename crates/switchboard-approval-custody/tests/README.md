# switchboard-approval-custody tests

- `tests/integration/main.rs`: V11 scripted-link and scripted-harness proofs for `ApprovalCustodyService` (rows 2, 3, 4, 6, and 9): request ID minting & frozen digest invariants, held-while-not-ready behavior under an injected clock, 256 capacity cap vs Central `TooManyOutstanding`, all `DeliverEndingReply` branches & claim-before-received ordering, Mac-first stops across all four lifecycle positions & reconnect retries, `RunNotRegistered` retirement, `AuthorityEnded` fencing, and replaced-holder / new-run isolation.
