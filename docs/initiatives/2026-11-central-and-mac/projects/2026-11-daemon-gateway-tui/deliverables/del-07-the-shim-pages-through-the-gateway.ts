import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  id: 'DEL-07',
  title: 'The shim asks the gateway for each page the screen asks for, from the gateway\'s bounded copy, with search from the TUI',
  destination: {
    page: '../2026-11-session-stream/m3-m4-deliverables.html',
    fragment: 'd-g07',
  },
  scope: {
    needs: ['N4', 'N7'],
    rules: ['R8', 'R16', 'R34', 'R35', 'R36', 'R37'],
    designItems: ['M11', 'M13', 'M14'],
    issues: [
      { id: 'gateway-source-interface-gains-a-page-read', title: 'Replace DEL-01\'s minimal fixture page-read route with the bounded multi-session cache and Router search' },
      { id: 'shim-answers-the-screens-page-requests-from-the-gateway', title: 'Make the shim answer each of the screen\'s page requests by asking the gateway, with short pages, cursors and cancel, and stop loading the whole history at open' },
      { id: 'gateway-bounded-copy-and-whole-message-assembly', title: 'Keep the gateway\'s bounded, derived copy of open sessions, assemble whole messages from item pages within the bound, refuse what cannot fit, and merge late and unloaded changes' },
      { id: 'search-from-the-tui', title: 'Our search command and page: results as you type, a hit in its context, and "open in the transcript" within the 600-message bound' },
      { id: 'paging-journey-on-recorded-turns', title: 'Extend the Stage 1 TUI journey to count page requests, read the gateway\'s memory counters and read the rows drawn' },
    ],
    verificationChecks: ['V7', 'V14'],
  },
  kind: 'core',
});
