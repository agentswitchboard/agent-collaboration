import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  id: 'DEL-02',
  title: 'Stage 2 · the first live link: the daemon carries a live watch and its pages from the session\'s Router to the TUI on another Mac',
  destination: {
    page: '../2026-11-session-stream/m3-m4-deliverables.html',
    fragment: 'd-g02',
  },
  scope: {
    needs: ['N2', 'N3'],
    rules: ['R2', 'R5', 'R6', 'R7', 'R8', 'R15', 'R16', 'R38', 'R41', 'R54'],
    designItems: ['M2', 'M10', 'M18'],
    issues: [
      { id: 'agentstudio-daemon-quic-to-session-port-bridge', title: 'Build the daemon in the TUI\'s repository (D12), taking the Router\'s session shapes, read-call types and ticket verification at a pinned revision; how it is released and installed on the session\'s Mac, and where the signing rule for its binaries is stated, is to be designed (D12 = the TUI\'s repository); accept the gateway\'s connection for its machine, verify Central\'s signed workspace ticket locally, end follows on a pushed revocation, and bridge each follow and page request to the Router\'s session reads, one cancellable read per request' },
      { id: 'tui-gateway-and-client-live-watch-stream', title: 'Connect the gateway\'s source interface to the link (DEL-03) and render live turns through the honest endings: continue, start again, stop, and lost' },
      { id: 'session-list-from-central', title: 'Answer the TUI\'s session list and title filter from Central\'s list (sessions DEL-22), never over the link' },
      { id: 'feels-local-measured-against-this-mac', title: 'Time opening, scrolling and live text to the screen\'s store on two compared clocks, against the same actions on this Mac' },
      { id: 'retire-quinn-proof-peer-at-the-compiled-journey', title: 'Retire the quinn proof peer (agentstudio-gateway-proof) and its fixture check (verify-quinn-fixture) once the compiled journey shows its three observations on the new link (D3): nothing committed early; the same rows kept on the same renderer after the link is lost; a wrong peer reads nothing and adds no row' },
      { id: 'phase-2-client-journey-run-on-the-final-build', title: 'Run the first live journey on two Macs on the final build with Claude (through ACP), Cursor and Antigravity: Router, daemon, gateway and the real TUI' },
    ],
    verificationChecks: ['V2'],
  },
  kind: 'core',
});
