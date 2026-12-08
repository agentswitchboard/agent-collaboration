import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  id: 'DEL-03',
  title: 'The link itself: the wire, the four state machines built in M3 (the fifth, for commands, specified now and built in M4) and the tokio-quiche adapters, proven on real sockets with a scripted source; M3 accepts no command',
  destination: {
    page: '../2026-11-session-stream/m3-m4-deliverables.html',
    fragment: 'd-g03',
  },
  scope: {
    needs: ['N5', 'N6'],
    rules: ['R5', 'R7', 'R9', 'R10', 'R11', 'R12', 'R13', 'R14', 'R15', 'R16', 'R17', 'R18', 'R19', 'R30', 'R31', 'R32', 'R33'],
    designItems: ['M4', 'M5', 'M6', 'M7', 'M8', 'M9'],
    issues: [
      { id: 'link-wire-crate-messages-classes-and-limits', title: 'Write the types-only link wire crate in the TUI\'s repository (D12): every message with its named endings, the classes, the fixed limits, an application tag on every stream and a reserved command stream kind, with each item carried as bytes it never opens, so the crate needs nothing from the Router' },
      { id: 'four-pure-state-machines-with-hegel-models', title: 'Write the connection, follow, page and offer machines as pure code with the clock passed in, including applying a switch, re-ranking and resuming from confirmed positions, each with its Hegel state-machine test, and prove that no command is accepted in M3' },
      { id: 'tokio-quiche-adapters-with-fixed-windows-and-own-wake', title: 'Write the gateway and daemon adapters on stock tokio-quiche with BBR v2: fixed windows, one stream per request, search and inspect as page-kind calls, control and live drained every turn, a wake of their own, connection room for control kept apart, and a fence on reconnect' },
      { id: 'simulated-network-test-of-machines-and-adapters', title: 'Run the machines and adapters against each other on a simulated network with delay, reordering and partition' },
      { id: 'real-socket-link-test-pair-replaces-the-quinn-proof', title: 'Build the signed real-socket link test pair with a scripted source, including round 22\'s wrong builds; this deliverable neither extends nor deletes the draft\'s quinn proof peer, which DEL-02 retires' },
    ],
    verificationChecks: ['V5', 'V6', 'V8', 'V13'],
  },
  kind: 'core',
});
