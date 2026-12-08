import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  id: 'DEL-01',
  title: 'Stage 1 · TUI cutover and local gateway consuming Router published schema and recorded turns',
  destination: {
    page: '../2026-11-session-stream/m3-m4-deliverables.html',
    fragment: 'd-g01',
  },
  scope: {
    needs: ['N1', 'N2', 'N5'],
    rules: ['R1', 'R3', 'R4', 'R5', 'R6', 'R20', 'R21', 'R22', 'R23', 'R24', 'R25', 'R26', 'R27', 'R28', 'R29', 'R52', 'R53'],
    designItems: ['M1', 'M3', 'M12', 'M13', 'M19'],
    issues: [
      { id: 'tui-cutover-to-router-published-schema-and-examples', title: 'Cut agentswitchboard-tui over from draft PR #4 sample fixtures to the Stage 1 Router-published read-slice schema export and recorded Claude, Cursor, and Antigravity turns (before Stage 2 endpoint serving)' },
      { id: 'tui-local-gateway-serves-recorded-turns-cleanly', title: 'Serve the recorded turns through the TUI local gateway socket while tolerating sparse sequence gaps and preserving nested tool payloads untouched' },
      { id: 'tui-quic-test-peer-replay-cancellation-and-limits', title: 'Replay the recorded turns through the local gateway, verifying cancellation and the frame limit; the QUIC test peer moves to DEL-03, on tokio-quiche, and the draft\'s quinn proof is not extended' },
      { id: 'minimal-fixture-page-read-route-for-v10', title: 'The minimal fixture page-read route on the local gateway, for V10: a page read on the gateway\'s source interface and socket, answered by the replay source from recorded turns' },
      { id: 'shim-publication-gate-and-whole-messages', title: 'Build the shim\'s publication gate: stop a session\'s events, hand over whole-message pages with the text so far, send a marker, release newer events only on our plugin\'s confirmation, and send additions only where they belong' },
      { id: 'our-plugins-load-confirm-and-show-status', title: 'Write our effect-free plugins, listed by the shim, with types generated from Rust: the marker answer, the link status line, stale-tab marks and the M3 approval status line' },
      { id: 'screen-stream-kept-alive-and-writes-refused', title: 'Keep the screen\'s own stream alive while the link is down, refuse every TUI write in M3 except our plugins\' calls, and keep one stable id per row on every screen' },
      { id: 'probes-become-lasting-tests-and-compiled-app', title: 'Turn probes 1 to 7, P9 and P14 into lasting tests against the real shim, and run our plugins in the compiled app' },
    ],
    verificationChecks: ['V1', 'V3', 'V4', 'V10', 'V11', 'V12'],
  },
  kind: 'core',
});
