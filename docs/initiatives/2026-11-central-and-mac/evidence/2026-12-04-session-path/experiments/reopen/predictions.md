# Predictions before the native reopen run

- INFERRED. An explicit saved session can route offline if the local launch shim supplies the bootstrap session, metadata, newest page and supporting read models. I expect ordinary startup cost may miss one second even with practically immediate reads.
- INFERRED. A recent store and an hours-old store should take similar time to render. Both must identify the display as offline and action state as unvalidated. A fresh device should have no transcript and a separate wait state.
- INFERRED. The public plugin can observe or navigate to a session and manage tabs. I expect it cannot read exact scroll or composer state, or restore a row plus offset. Try supported options and an approximate position.
- INFERRED. A read fence plus an ordered event suffix should keep existing text exact, anchored context intact and no blank frame. A non-prefix cut needs explicit reconciliation and should preserve only surviving anchors. A blind old-page refresh is a negative control candidate.
- INFERRED. The shim can refuse stale permission/interrupt requests at the local boundary. Native client status and action controls may require both a display policy and mutation checks. Holding old permissions as actionable until authoritative refresh is unsafe.
- INFERRED. Persist the selected session continuously, before backgrounding if possible. Abrupt kill will skip orderly shutdown hooks. Look for stock persisted drafts and what depends on route.
