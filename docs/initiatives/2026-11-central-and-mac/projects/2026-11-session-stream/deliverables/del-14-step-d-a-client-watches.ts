import { defineDeliverable } from '../design-sdk.generated.ts';

export default defineDeliverable({
  kind: 'core',
  id: "DEL-14",
  title: "D · The read calls: inspect, page, follow, search, and continuing from an exact position",
  destination: { page: 'm3-m4-deliverables.html', fragment: 'd-ss14' },
  scope: {
    needs: ["U1","U3","U4","U5"],
    rules: ["R37","R38","R39","R51","R52","R53","R54","R55","R56","R57","R58","R59"],
    designItems: ["M20"],
    issues: [
      { id: "additions-batched-and-never-saved", title: "Live text sent as it is written, batched, and the whole text so far after a page or a reconnect (R37)" },
      { id: "a-reader-continues-from-an-event-number", title: "A reader continues from an exact position: a saved history is honoured after a Router restart; a run held only in memory or a replaced history answers \"start again\"; a position ahead is refused (R38)" },
      { id: "a-slow-reader-is-cut-off-not-waited-for", title: "A slow reader is cut off, not waited for" },
      { id: "the-tui-shows-a-real-turn", title: "Direct watcher proves a real live turn through switchboard-session-ports (HTTP /mcp/session serving runs in mac-cutover/DEL-15; live TUI + daemon journey runs in daemon-gateway-tui/DEL-02)" },
    ],
    verificationChecks: ["V22","V23","V24","V26","V27"],
  },
});
